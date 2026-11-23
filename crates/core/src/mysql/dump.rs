//! Reading `.sql` dump files without running them: [`scan`] lists what a file creates and how
//! many rows it inserts, [`rewrite`] applies the narrow cross-version fixes an import may need.
//! Both stream the file through one tokenizer that knows MySQL's quoting, comments, executable
//! comments and the client's `DELIMITER` command, so text inside strings never splits a
//! statement. Only the current statement is held in memory.

use crate::{Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};

const BOM: &[u8] = b"\xEF\xBB\xBF";
/// MariaDB's first line since 11.x, which MySQL's client refuses as an unknown command.
const SANDBOX: &[u8] = b"/*M!999999\\- enable the sandbox mode */";
const COMPLETED: &str = "-- Dump completed";
const NO_PRIVILEGES: &str = "insufficient privileges";
const NOT_UTF8: &str = "the file is not UTF-8 text";

/// What [`scan`] found in a dump.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DumpSummary {
    /// Base tables and MariaDB sequences the file creates, in file order; a view's stand-in table
    /// is not one.
    pub tables: Vec<String>,
    /// Views the file creates, in file order.
    pub views: Vec<String>,
    /// Procedures and functions.
    pub routines: u32,
    pub triggers: u32,
    pub events: u32,
    /// Rows inserted per table, by the last part of its name; a created table starts at zero, a
    /// sequence has none.
    pub rows: BTreeMap<String, RowCount>,
    /// The database of every `USE` and `CREATE DATABASE`, and of every qualified name a statement
    /// creates or inserts into, such as `other` in `INSERT INTO other.t`, in file order.
    pub databases: Vec<String>,
    /// Collations named outside `INSERT` data.
    pub collations: BTreeSet<String>,
    /// The distinct `DEFINER=` accounts of `CREATE` and `ALTER` headers as `user@host`, in file
    /// order.
    pub definers: Vec<String>,
    /// MariaDB's first-line sandbox marker is there.
    pub sandbox_line: bool,
    /// The file ends with mysqldump's `-- Dump completed` comment.
    pub completed: bool,
    /// mysqldump's "insufficient privileges" comments, without the leading `--`.
    pub missing_privileges: Vec<String>,
}

/// Rows a file inserts into one table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RowCount {
    Exact(u64),
    /// `INSERT IGNORE`, `REPLACE`, `ON DUPLICATE KEY UPDATE`, `INSERT … SELECT` or `INSERT … SET`:
    /// the file doesn't tell how many rows the table ends up with.
    Uncountable,
}

impl RowCount {
    fn add(self, other: RowCount) -> RowCount {
        match (self, other) {
            (RowCount::Exact(a), RowCount::Exact(b)) => RowCount::Exact(a + b),
            _ => RowCount::Uncountable,
        }
    }
}

/// Which fixes [`rewrite`] applies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixRules {
    /// Collations to replace, each with its replacement; names compare case-insensitively.
    pub collations: BTreeMap<String, String>,
    /// Removes `DEFINER=…` clauses, so the objects belong to the importing account.
    pub strip_definers: bool,
    /// Removes MariaDB's first-line sandbox marker.
    pub strip_sandbox: bool,
}

/// What [`rewrite`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FixReport {
    /// Collation names replaced.
    pub collations: u32,
    /// `DEFINER=` clauses removed.
    pub definers: u32,
    /// The sandbox line was removed.
    pub sandbox: bool,
}

/// Reads a whole dump. Fails with [`Error::Invalid`] when it is not UTF-8 text.
pub fn scan(input: impl BufRead) -> Result<DumpSummary> {
    let mut s = DumpSummary::default();
    let tail = read(input, |piece| {
        match piece {
            Piece::Sandbox(_) => s.sandbox_line = true,
            Piece::Statement(_, Body::Rows(target, count)) => {
                if let Some(schema) = target.schema {
                    s.databases.push(schema.into());
                }
                if let Some(table) = target.table {
                    let total = s.rows.entry(table.into()).or_insert(RowCount::Exact(0));
                    *total = total.add(count);
                }
            }
            Piece::Statement(_, Body::Other(tokens)) => summarize(&mut s, tokens),
            Piece::Statement(..) => {}
        }
        Ok(())
    })?;
    s.completed = tail.completed;
    s.missing_privileges = tail.missing_privileges;
    // mysqldump before 8.0 and phpMyAdmin create a stand-in table first for each view.
    let views = &s.views;
    s.tables.retain(|table| !views.contains(table));
    s.rows.retain(|table, _| !views.contains(table));
    Ok(s)
}

/// Copies a dump to `output` with `rules` applied. Only statements other than `INSERT` and
/// `REPLACE` change; everything else is copied byte for byte. Fails with [`Error::Invalid`] when
/// the input is not UTF-8 text.
pub fn rewrite(input: impl BufRead, mut output: impl Write, rules: &FixRules) -> Result<FixReport> {
    let mut report = FixReport::default();
    read(input, |piece| {
        match piece {
            Piece::Sandbox(_) if rules.strip_sandbox => report.sandbox = true,
            Piece::Sandbox(raw) | Piece::Statement(raw, Body::Nothing | Body::Rows(..)) => {
                output.write_all(raw)?
            }
            Piece::Statement(raw, Body::Other(tokens)) => {
                fix(&mut output, raw, tokens, rules, &mut report)?
            }
        }
        Ok(())
    })?;
    output.flush()?;
    Ok(report)
}

fn summarize(s: &mut DumpSummary, tokens: &[Token]) {
    if let Some((object, schema)) = object(tokens) {
        s.databases.extend(schema);
        match object {
            Object::Table(name) => {
                s.rows.entry(name.clone()).or_insert(RowCount::Exact(0));
                push_new(&mut s.tables, name);
            }
            Object::Sequence(name) => push_new(&mut s.tables, name),
            Object::View(name) => push_new(&mut s.views, name),
            Object::Routine => s.routines += 1,
            Object::Trigger => s.triggers += 1,
            Object::Event => s.events += 1,
            Object::Database(name) => s.databases.push(name),
        }
    }
    if let Some((_, _, account)) = header_definer(tokens) {
        push_new(&mut s.definers, account);
    }
    for (i, token) in tokens.iter().enumerate() {
        if is_collation(tokens, i) {
            s.collations.insert(token.text.clone());
        }
    }
}

fn push_new(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// Writes one statement with its collations replaced and its definers removed, as `rules` say.
fn fix(
    output: &mut impl Write,
    raw: &[u8],
    tokens: &[Token],
    rules: &FixRules,
    report: &mut FixReport,
) -> Result<()> {
    let mut at = 0;
    let mut edit = |start: usize, end: usize, with: &str| -> Result<()> {
        output.write_all(&raw[at..start])?;
        output.write_all(with.as_bytes())?;
        at = end;
        Ok(())
    };
    let definer = header_definer(tokens).filter(|_| rules.strip_definers);
    for (i, token) in tokens.iter().enumerate() {
        if let Some((first, last, _)) = &definer
            && *first == i
        {
            edit(token.start, tokens[*last].end, "")?;
            report.definers += 1;
        }
        let replacement = || {
            let mut rules = rules.collations.iter();
            rules.find(|(from, _)| from.eq_ignore_ascii_case(&token.text))
        };
        if is_collation(tokens, i)
            && let Some((_, to)) = replacement()
        {
            edit(token.start, token.end, to)?;
            report.collations += 1;
        }
    }
    output.write_all(&raw[at..])?;
    Ok(())
}

/// What a statement other than `INSERT` creates or switches to.
enum Object {
    Table(String),
    /// A MariaDB sequence, which `SHOW FULL TABLES` lists among the tables.
    Sequence(String),
    View(String),
    Routine,
    Trigger,
    Event,
    /// `USE` or `CREATE DATABASE`.
    Database(String),
}

/// What a statement creates or switches to, and the database its object name is qualified with.
fn object(tokens: &[Token]) -> Option<(Object, Option<String>)> {
    let first = tokens.first()?;
    if first.is("USE") {
        return Some((Object::Database(tokens.get(1)?.name()?.into()), None));
    }
    if !first.is("CREATE") {
        return None;
    }
    let mut i = 1;
    while let Some(next) = after_modifier(tokens, i) {
        i = next;
    }
    let kind = tokens.get(i)?;
    let (name, schema) = name_at(tokens, i + 1).unzip();
    let object = if kind.is("TABLE") {
        Object::Table(name?)
    } else if kind.is("SEQUENCE") {
        Object::Sequence(name?)
    } else if kind.is("VIEW") {
        Object::View(name?)
    } else if kind.is("PROCEDURE") || kind.is("FUNCTION") {
        Object::Routine
    } else if kind.is("TRIGGER") {
        Object::Trigger
    } else if kind.is("EVENT") {
        Object::Event
    } else if kind.is("DATABASE") || kind.is("SCHEMA") {
        Object::Database(name?)
    } else {
        return None;
    };
    Some((object, schema.flatten()))
}

/// Where the header modifier at `i` ends (`OR REPLACE`, `AGGREGATE`, `ALGORITHM = x`,
/// `DEFINER = …`, `SQL SECURITY x`), or `None` when there is none.
fn after_modifier(tokens: &[Token], i: usize) -> Option<usize> {
    let token = tokens.get(i)?;
    if token.is("OR") || token.is("REPLACE") || token.is("AGGREGATE") {
        Some(i + 1)
    } else if token.is("ALGORITHM") || token.is("SQL") {
        Some(i + 3)
    } else {
        Some(definer(tokens, i)?.0 + 1)
    }
}

/// The `DEFINER` clause among the modifiers that open a `CREATE` or `ALTER` statement, or a
/// statement that starts with one, as mysqldump puts a trigger's into an executable comment of
/// its own: the indexes of its first and last tokens, and the account. A `definer` in a routine's
/// body is the routine's own code and never matches.
fn header_definer(tokens: &[Token]) -> Option<(usize, usize, String)> {
    let first = tokens.first()?;
    let mut i = usize::from(first.is("CREATE") || first.is("ALTER"));
    loop {
        if let Some((last, account)) = definer(tokens, i) {
            return Some((i, last, account));
        }
        i = after_modifier(tokens, i)?;
    }
}

/// The name at `i`, after an optional `IF NOT EXISTS`, and the database it is qualified with.
fn name_at(tokens: &[Token], mut i: usize) -> Option<(String, Option<String>)> {
    if tokens.get(i).is_some_and(|t| t.is("IF")) {
        i += 3;
    }
    let mut name = tokens.get(i)?.name()?;
    let mut schema = None;
    while tokens.get(i + 1).is_some_and(|t| t.is_punct(b'.')) {
        i += 2;
        schema = Some(name);
        name = tokens.get(i)?.name()?;
    }
    Some((name.into(), schema.map(Into::into)))
}

/// A `DEFINER = user@host` clause starting at `i` (`CURRENT_USER`, `CURRENT_USER()` and a bare
/// role too): the index of its last token, and the account as `user@host`.
fn definer(tokens: &[Token], i: usize) -> Option<(usize, String)> {
    let at = |n: usize| tokens.get(i + n);
    let punct = |n: usize, c: u8| at(n).is_some_and(|t| t.is_punct(c));
    if !at(0)?.is("DEFINER") || !punct(1, b'=') {
        return None;
    }
    let user = at(2).filter(|t| t.is_value())?;
    if user.is("CURRENT_USER") {
        let call = punct(3, b'(') && punct(4, b')');
        return Some((i + if call { 4 } else { 2 }, "CURRENT_USER".into()));
    }
    match at(4) {
        Some(host) if punct(3, b'@') && host.is_value() => {
            Some((i + 4, format!("{}@{}", user.text, host.text)))
        }
        _ => Some((i + 2, user.text.clone())),
    }
}

/// Whether the token at `i` names a collation: a bare word after `COLLATE`, `COLLATE =` or
/// `collation_… =`, as in `SET collation_connection = utf8mb4_0900_ai_ci`.
fn is_collation(tokens: &[Token], i: usize) -> bool {
    let before = |back: usize| i.checked_sub(back).map(|at| &tokens[at]);
    let setting = |t: &Token| {
        t.is("COLLATE")
            || (t.kind == Kind::Word && t.text.to_ascii_lowercase().starts_with("collation_"))
    };
    tokens[i].kind == Kind::Word
        && match before(1) {
            Some(t) if t.is("COLLATE") => true,
            Some(t) if t.is_punct(b'=') => before(2).is_some_and(setting),
            _ => false,
        }
}

/// A part of the input, in order; together the parts are the whole input, byte for byte.
enum Piece<'a> {
    /// MariaDB's sandbox marker line, with its line break (and a BOM before it, if any).
    Sandbox(&'a [u8]),
    /// A statement with the comments and blank space before it, through its delimiter; at the
    /// end of the input, whatever is left.
    Statement(&'a [u8], Body<'a>),
}

enum Body<'a> {
    /// Only comments and blank space.
    Nothing,
    /// `INSERT` or `REPLACE`.
    Rows(Target<'a>, RowCount),
    /// Any other statement, its tokens' spans relative to the statement's bytes.
    Other(&'a [Token]),
}

/// The table an `INSERT` or `REPLACE` writes to, as far as it could be read.
struct Target<'a> {
    table: Option<&'a str>,
    /// The database a qualified name names.
    schema: Option<&'a str>,
}

/// What the comments said, known once the whole input was read.
struct Tail {
    completed: bool,
    missing_privileges: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A keyword, a bare name or a number.
    Word,
    /// A backtick-quoted name; its text has doubled backticks undone.
    Ident,
    /// A `'…'` or `"…"` string; its text has doubled quotes undone and backslashes dropped.
    Str,
    /// Any other character outside quotes and comments.
    Punct(u8),
}

#[derive(Debug)]
struct Token {
    kind: Kind,
    text: String,
    start: usize,
    end: usize,
}

impl Token {
    fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    fn is_punct(&self, c: u8) -> bool {
        self.kind == Kind::Punct(c)
    }

    fn is_value(&self) -> bool {
        !matches!(self.kind, Kind::Punct(_))
    }

    fn name(&self) -> Option<&str> {
        matches!(self.kind, Kind::Word | Kind::Ident).then_some(self.text.as_str())
    }
}

/// The current statement, as far as it has been read.
#[derive(Default)]
struct Statement {
    /// It has a token.
    code: bool,
    /// It starts with `INSERT` or `REPLACE`; its tokens are counted, not kept.
    insert: Option<Insert>,
    tokens: Vec<Token>,
}

impl Statement {
    fn push(&mut self, token: Token) {
        if !self.code {
            self.code = true;
            if token.is("INSERT") || token.is("REPLACE") {
                self.insert = Some(Insert::new(token.is("REPLACE")));
                return;
            }
        }
        match &mut self.insert {
            Some(insert) => insert.push(&token),
            None => self.tokens.push(token),
        }
    }

    /// Whether a token of `kind` starting now needs its text.
    fn wants_text(&self, kind: Kind) -> bool {
        let counting = self.insert.as_ref().is_some_and(|i| i.at == At::Values);
        !(counting && kind == Kind::Str)
    }
}

/// Where an `INSERT` or `REPLACE` statement is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// Before `INTO` and the table.
    Head,
    Into,
    /// After `name.`, so the table name follows.
    Dot,
    /// After the table name.
    Table,
    /// Inside a column or partition list this deep.
    List(u32),
    /// After `VALUES`, counting rows.
    Values,
    /// Rows come from a `SELECT`, a `SET` or something else.
    Other,
}

struct Insert {
    table: Option<String>,
    schema: Option<String>,
    at: At,
    /// `INSERT IGNORE`, `REPLACE` or `ON DUPLICATE KEY UPDATE`.
    uncountable: bool,
    depth: u32,
    rows: u64,
}

impl Insert {
    fn new(replace: bool) -> Self {
        Self {
            table: None,
            schema: None,
            at: At::Head,
            uncountable: replace,
            depth: 0,
            rows: 0,
        }
    }

    fn push(&mut self, t: &Token) {
        const MODIFIERS: [&str; 3] = ["LOW_PRIORITY", "DELAYED", "HIGH_PRIORITY"];
        self.at = match self.at {
            At::Head if MODIFIERS.iter().any(|m| t.is(m)) => At::Head,
            At::Head if t.is("IGNORE") => {
                self.uncountable = true;
                At::Head
            }
            At::Head if t.is("INTO") => At::Into,
            At::Head | At::Into | At::Dot => match t.name() {
                Some(name) => {
                    let before = self.table.replace(name.into());
                    if self.at == At::Dot {
                        self.schema = before;
                    }
                    At::Table
                }
                None => At::Other,
            },
            At::Table if t.is_punct(b'.') => At::Dot,
            At::Table if t.is_punct(b'(') => At::List(1),
            At::Table if t.is("PARTITION") => At::Table,
            At::Table if t.is("VALUES") || t.is("VALUE") => At::Values,
            At::List(1) if t.is_punct(b')') => At::Table,
            At::List(depth) if t.is_punct(b')') => At::List(depth - 1),
            At::List(depth) if t.is_punct(b'(') => At::List(depth + 1),
            At::List(depth) => At::List(depth),
            At::Values => {
                match (self.depth, t.kind) {
                    (0, Kind::Punct(b'(')) => {
                        self.rows += 1;
                        self.depth = 1;
                    }
                    (_, Kind::Punct(b'(')) => self.depth += 1,
                    (1.., Kind::Punct(b')')) => self.depth -= 1,
                    (0, _) if t.is("ON") => self.uncountable = true,
                    _ => {}
                }
                At::Values
            }
            At::Table | At::Other => At::Other,
        };
    }

    fn count(&self) -> RowCount {
        match self.at == At::Values && !self.uncountable {
            true => RowCount::Exact(self.rows),
            false => RowCount::Uncountable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Code,
    /// Inside a string or a backtick name opened by this quote.
    Quoted(u8),
    /// After a backslash inside a string.
    Escaped(u8),
    LineComment,
    BlockComment,
}

/// The tokenizer. `buf` holds the current statement from `start`, read up to `pos`, and the rest
/// of the last line read.
struct Lexer {
    buf: Vec<u8>,
    start: usize,
    pos: usize,
    state: State,
    /// Inside `/*! … */` or `/*M! … */`, whose content is code.
    exec: bool,
    delimiter: Vec<u8>,
    /// The token being read: its kind, where it starts in `buf`, and whether its text is kept.
    token: Option<(Kind, usize, bool)>,
    text: Vec<u8>,
    /// Where the line comment being read starts in `buf`.
    comment: usize,
    statement: Statement,
    /// The last thing read was the `-- Dump completed` comment.
    completed: bool,
    missing_privileges: Vec<String>,
}

/// Splits `input` into [`Piece`]s for `on`, line by line.
fn read(mut input: impl BufRead, mut on: impl FnMut(Piece) -> Result<()>) -> Result<Tail> {
    let mut lexer = Lexer {
        buf: Vec::new(),
        start: 0,
        pos: 0,
        state: State::Code,
        exec: false,
        delimiter: b";".to_vec(),
        token: None,
        text: Vec::new(),
        comment: 0,
        statement: Statement::default(),
        completed: false,
        missing_privileges: Vec::new(),
    };
    let mut first = true;
    loop {
        lexer.compact();
        let line_start = lexer.buf.len();
        if input.read_until(b'\n', &mut lexer.buf)? == 0 {
            break;
        }
        let line = &lexer.buf[line_start..];
        if std::str::from_utf8(line).is_err() {
            return Err(Error::Invalid(NOT_UTF8));
        }
        if std::mem::take(&mut first) {
            let bom = if line.starts_with(BOM) { BOM.len() } else { 0 };
            let sandbox = line[bom..].strip_prefix(SANDBOX);
            if sandbox.is_some_and(|rest| rest.iter().all(u8::is_ascii_whitespace)) {
                on(Piece::Sandbox(line))?;
                lexer.buf.clear();
                continue;
            }
            lexer.pos += bom;
        }
        if lexer.between_statements()
            && let Some(delimiter) = delimiter_command(&lexer.buf[lexer.pos..])
        {
            lexer.delimiter = delimiter;
            lexer.completed = false;
            lexer.pos = lexer.buf.len();
            continue;
        }
        lexer.lex(&mut on)?;
    }
    lexer.finish(&mut on)
}

/// The new delimiter if `line` is the client's `DELIMITER x` command.
fn delimiter_command(line: &[u8]) -> Option<Vec<u8>> {
    let line = line.trim_ascii_start();
    let (command, rest) = line.split_at_checked(9)?;
    if !command.eq_ignore_ascii_case(b"delimiter") || !rest.first()?.is_ascii_whitespace() {
        return None;
    }
    let delimiter = rest.trim_ascii().split(u8::is_ascii_whitespace).next()?;
    (!delimiter.is_empty()).then(|| delimiter.to_vec())
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

impl Lexer {
    fn between_statements(&self) -> bool {
        self.state == State::Code && !self.exec && !self.statement.code
    }

    /// Drops the pieces already handed out, once per line so a long line costs no more.
    fn compact(&mut self) {
        let done = std::mem::take(&mut self.start);
        if done == 0 {
            return;
        }
        self.buf.drain(..done);
        self.pos -= done;
        self.comment = self.comment.saturating_sub(done);
        if let Some((_, start, _)) = &mut self.token {
            *start -= done;
        }
    }

    fn lex(&mut self, on: &mut impl FnMut(Piece) -> Result<()>) -> Result<()> {
        while self.pos < self.buf.len() {
            let b = self.buf[self.pos];
            let next = self.buf.get(self.pos + 1).copied();
            self.pos += 1;
            match self.state {
                State::Code => self.code(b, next, on)?,
                State::Quoted(quote) if b == quote && next == Some(quote) => {
                    self.keep(quote);
                    self.pos += 1;
                }
                State::Quoted(quote) if b == quote => {
                    self.state = State::Code;
                    self.end_token();
                }
                State::Quoted(quote) if b == b'\\' && quote != b'`' => {
                    self.state = State::Escaped(quote)
                }
                State::Quoted(_) => self.keep(b),
                State::Escaped(quote) => {
                    self.keep(b);
                    self.state = State::Quoted(quote);
                }
                State::LineComment if b == b'\n' => {
                    self.end_comment(self.pos - 1);
                    self.state = State::Code;
                }
                State::LineComment => {}
                State::BlockComment if b == b'*' && next == Some(b'/') => {
                    self.pos += 1;
                    self.state = State::Code;
                }
                State::BlockComment => {}
            }
        }
        Ok(())
    }

    /// One byte of code at `pos - 1`.
    fn code(
        &mut self,
        b: u8,
        next: Option<u8>,
        on: &mut impl FnMut(Piece) -> Result<()>,
    ) -> Result<()> {
        let at = self.pos - 1;
        if self.buf[at..].starts_with(&self.delimiter) {
            self.pos = at;
            self.end_token();
            self.pos += self.delimiter.len();
            self.completed = false;
            return self.end_statement(on);
        }
        if is_word(b) {
            if self.token.is_none() {
                self.begin(Kind::Word, at);
            }
            self.keep(b);
            return Ok(());
        }
        self.pos = at;
        self.end_token();
        self.pos += 1;
        let after = self.buf.get(at + 2).copied();
        match (b, next) {
            (b'\'' | b'"' | b'`', _) => {
                self.begin(if b == b'`' { Kind::Ident } else { Kind::Str }, at);
                self.state = State::Quoted(b);
            }
            (b'#', _) => self.begin_comment(at),
            (b'-', Some(b'-')) if after.is_none_or(|c| c.is_ascii_whitespace() || c < 0x20) => {
                self.begin_comment(at)
            }
            (b'/', Some(b'*')) => {
                let marker = &self.buf[at + 2..];
                let skip = match marker.first() {
                    Some(b'!') => 1,
                    _ if marker.starts_with(b"M!") => 2,
                    _ => {
                        self.pos += 1;
                        self.state = State::BlockComment;
                        self.completed = false;
                        return Ok(());
                    }
                };
                let version = marker[skip..].iter().take_while(|c| c.is_ascii_digit());
                self.pos += 1 + skip + version.count();
                self.exec = true;
                self.completed = false;
            }
            (b'*', Some(b'/')) if self.exec => {
                self.pos += 1;
                self.exec = false;
            }
            _ if b.is_ascii_whitespace() => {}
            _ => {
                self.begin(Kind::Punct(b), at);
                self.end_token();
            }
        }
        Ok(())
    }

    fn begin(&mut self, kind: Kind, at: usize) {
        self.token = Some((kind, at, self.statement.wants_text(kind)));
        self.text.clear();
    }

    fn keep(&mut self, b: u8) {
        if let Some((_, _, true)) = self.token {
            self.text.push(b);
        }
    }

    /// Ends the token being read, if any, at `pos`.
    fn end_token(&mut self) {
        let Some((kind, start, _)) = self.token.take() else {
            return;
        };
        self.completed = false;
        self.statement.push(Token {
            kind,
            text: String::from_utf8_lossy(&self.text).into_owned(),
            start: start - self.start,
            end: self.pos - self.start,
        });
    }

    fn begin_comment(&mut self, at: usize) {
        self.comment = at;
        self.state = State::LineComment;
    }

    /// Ends the line comment that runs from `comment` to `end`.
    fn end_comment(&mut self, end: usize) {
        let text = String::from_utf8_lossy(&self.buf[self.comment..end]);
        let text = text.trim_end();
        self.completed = text.starts_with(COMPLETED);
        if text.contains(NO_PRIVILEGES) {
            let text = text.trim_start_matches(['-', '#']).trim_start();
            self.missing_privileges.push(text.into());
        }
    }

    fn end_statement(&mut self, on: &mut impl FnMut(Piece) -> Result<()>) -> Result<()> {
        let statement = std::mem::take(&mut self.statement);
        let body = match (&statement.insert, statement.code) {
            (Some(insert), _) => {
                let target = Target {
                    table: insert.table.as_deref(),
                    schema: insert.schema.as_deref(),
                };
                Body::Rows(target, insert.count())
            }
            (None, true) => Body::Other(&statement.tokens),
            (None, false) => Body::Nothing,
        };
        on(Piece::Statement(&self.buf[self.start..self.pos], body))?;
        self.start = self.pos;
        Ok(())
    }

    /// Hands out what is left at the end of the input.
    fn finish(mut self, on: &mut impl FnMut(Piece) -> Result<()>) -> Result<Tail> {
        match self.state {
            State::Code => self.end_token(),
            State::LineComment => self.end_comment(self.buf.len()),
            _ => self.completed = false,
        }
        let completed = self.completed && !self.exec && !self.statement.code;
        if self.start < self.buf.len() {
            self.end_statement(on)?;
        }
        Ok(Tail {
            completed,
            missing_privileges: self.missing_privileges,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn fixture_bytes(name: &str) -> Vec<u8> {
        let path = format!("{}/src/mysql/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(path).unwrap()
    }

    fn fixture(name: &str) -> Cursor<Vec<u8>> {
        Cursor::new(fixture_bytes(name))
    }

    const FIXTURES: [&str; 3] = ["mysqldump80.sql", "phpmyadmin52.sql", "mariadb11.sql"];

    #[test]
    fn scans_mysqldump() {
        let s = scan(fixture("mysqldump80.sql")).unwrap();
        assert!(s.completed);
        assert!(s.databases.is_empty());
        assert_eq!(s.tables, ["keyless", "users"]);
        assert_eq!(s.views, ["active_users"]);
        assert_eq!((s.routines, s.triggers, s.events), (1, 1, 1));
        assert_eq!(s.rows["users"], RowCount::Exact(4));
        assert_eq!(s.rows["keyless"], RowCount::Exact(3));
        assert_eq!(s.definers, ["app@localhost"]);
        assert!(s.collations.contains("utf8mb4_0900_ai_ci"));
        assert!(!s.sandbox_line);
        assert!(s.missing_privileges.is_empty());
    }

    #[test]
    fn scans_phpmyadmin_multiline_inserts() {
        let s = scan(fixture("phpmyadmin52.sql")).unwrap();
        assert_eq!(s.rows["users"], RowCount::Exact(5));
        assert_eq!(s.rows["orders"], RowCount::Exact(2));
        assert_eq!(
            s.tables,
            ["orders", "users"],
            "the view's stand-in is no table"
        );
        assert_eq!(s.views, ["active_users"]);
        assert_eq!((s.routines, s.triggers, s.events), (1, 1, 1));
        assert!(!s.completed, "phpMyAdmin writes no footer");
        let collations = ["utf8mb4_0900_ai_ci", "utf8mb4_unicode_ci"];
        assert_eq!(s.collations, collations.map(String::from).into());
    }

    #[test]
    fn tricky_text_does_not_split_statements() {
        let s = scan("CREATE TABLE `a``b c` (`x` int);\r\nINSERT INTO `a``b c` VALUES (1,'a;b'),(2,'x),(y'),(3,'it\\'s'),(4,'q''q'),(5,'/* no */');\r\n".as_bytes()).unwrap();
        assert_eq!(s.tables, ["a`b c"]);
        assert_eq!(s.rows["a`b c"], RowCount::Exact(5));
    }

    #[test]
    fn names_with_dots_dashes_and_cyrillic() {
        let input = "CREATE TABLE IF NOT EXISTS `д-b.c`.`т``x y` (`id` int);\n\
                     INSERT INTO `д-b.c`.`т``x y` (`id`) VALUES (1),(2);\n\
                     INSERT INTO таблица VALUES (\"a\"\"b\",'#'),('--',\"\\\"\");\n";
        let s = scan(input.as_bytes()).unwrap();
        assert_eq!(s.tables, ["т`x y"]);
        assert_eq!(s.rows["т`x y"], RowCount::Exact(2));
        assert_eq!(s.rows["таблица"], RowCount::Exact(2));
    }

    #[test]
    fn bom_crlf_and_huge_line() {
        let mut input =
            "\u{FEFF}CREATE TABLE `t` (`id` int, `s` text);\r\nINSERT INTO `t` VALUES ".to_string();
        let (tuples, padding) = (200_000, "x".repeat(100));
        for i in 0..tuples {
            if i > 0 {
                input.push(',');
            }
            input += &format!("({i},'row {i};),(\\' {padding}')");
        }
        input += ";\r\n-- Dump completed\r\n";
        assert!(input.len() > 20_000_000);
        let s = scan(input.as_bytes()).unwrap();
        assert_eq!(s.tables, ["t"]);
        assert_eq!(s.rows["t"], RowCount::Exact(tuples));
        assert!(s.completed);
    }

    #[test]
    fn finds_use_and_create_database() {
        let s = scan("CREATE DATABASE `x`;\nUSE `x`;\n".as_bytes()).unwrap();
        assert_eq!(s.databases, ["x", "x"]);
        let s =
            scan("CREATE SCHEMA IF NOT EXISTS shop;\n/*!40000 USE `a``b` */;".as_bytes()).unwrap();
        assert_eq!(s.databases, ["shop", "a`b"]);
    }

    #[test]
    fn uncountable_inserts() {
        let input = "INSERT IGNORE INTO `a` VALUES (1);\n\
                     REPLACE INTO `b` VALUES (1);\n\
                     INSERT INTO `c` VALUES (1) ON DUPLICATE KEY UPDATE `x` = 1;\n\
                     INSERT INTO `d` SELECT * FROM `z`;\n\
                     INSERT INTO `e` SET `x` = 1;\n\
                     INSERT INTO `f` VALUES (1);\nINSERT IGNORE INTO `f` VALUES (2);\n\
                     INSERT INTO `g` (`x`) VALUES (CONCAT('a', '(b)')), (2);\n";
        let s = scan(input.as_bytes()).unwrap();
        for table in ["a", "b", "c", "d", "e", "f"] {
            assert_eq!(s.rows[table], RowCount::Uncountable, "{table}");
        }
        assert_eq!(s.rows["g"], RowCount::Exact(2));
    }

    #[test]
    fn footer_must_be_last_and_outside_strings() {
        let s =
            scan("INSERT INTO `t` VALUES (1);\n-- Dump completed\n-- more\n".as_bytes()).unwrap();
        assert!(!s.completed);
        let s = scan("INSERT INTO `t` VALUES ('\n-- Dump completed\n".as_bytes()).unwrap();
        assert!(!s.completed);
        let s = scan("INSERT INTO `t` VALUES (1)\n-- Dump completed\n".as_bytes()).unwrap();
        assert!(!s.completed, "the last statement never ended");
    }

    #[test]
    fn collects_insufficient_privileges_comments() {
        let input = "--\n-- insufficient privileges to SHOW CREATE PROCEDURE `p`\n-- does app@localhost have permissions on mysql.proc?\n\n-- Dump completed\n";
        let s = scan(input.as_bytes()).unwrap();
        assert_eq!(
            s.missing_privileges,
            ["insufficient privileges to SHOW CREATE PROCEDURE `p`"]
        );
        assert!(s.completed);
    }

    #[test]
    fn refuses_non_utf8() {
        let e = scan(&b"INSERT INTO `t` VALUES ('\xff');\n"[..]).unwrap_err();
        assert!(matches!(e, Error::Invalid("the file is not UTF-8 text")));
        let mut out = Vec::new();
        let e = rewrite(&b"\xc3\x28\n"[..], &mut out, &FixRules::default()).unwrap_err();
        assert!(matches!(e, Error::Invalid("the file is not UTF-8 text")));
    }

    #[test]
    fn rewrite_touches_ddl_only() {
        let input = "CREATE TABLE `t` (`c` text) COLLATE=utf8mb4_0900_ai_ci;\nINSERT INTO `t` VALUES ('utf8mb4_0900_ai_ci DEFINER=`root`@`%`');\n/*!50017 DEFINER=`root`@`localhost`*/\n";
        let rules = FixRules {
            collations: [("utf8mb4_0900_ai_ci".into(), "utf8mb4_unicode_ci".into())].into(),
            strip_definers: true,
            strip_sandbox: false,
        };
        let mut out = Vec::new();
        let report = rewrite(input.as_bytes(), &mut out, &rules).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("COLLATE=utf8mb4_unicode_ci;"));
        assert!(out.contains("VALUES ('utf8mb4_0900_ai_ci DEFINER=`root`@`%`');"));
        assert!(!out.contains("DEFINER=`root`@`localhost`"));
        assert_eq!((report.collations, report.definers), (1, 1));
    }

    #[test]
    fn rewrite_fixes_every_definer_and_collation_in_a_dump() {
        let rules = FixRules {
            collations: [("utf8mb4_uca1400_ai_ci".into(), "utf8mb4_unicode_ci".into())].into(),
            strip_definers: true,
            strip_sandbox: true,
        };
        let input = fixture_bytes("mariadb11.sql");
        let mut out = Vec::new();
        let report = rewrite(&input[..], &mut out, &rules).unwrap();
        assert_eq!(report.definers, 3, "trigger, procedure, view");
        assert_eq!(report.collations, 4, "table, trigger, routine, view");
        let fixed = scan(&out[..]).unwrap();
        assert!(fixed.definers.is_empty());
        assert_eq!(fixed.collations, ["utf8mb4_unicode_ci".to_string()].into());
        assert!(!fixed.sandbox_line);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("(3,'Carol','utf8mb4_uca1400_ai_ci DEFINER=`root`@`localhost`');"));
        assert!(text.contains("DEFAULT 'DEFINER=x'"));
        assert!(text.contains("SQL SECURITY DEFINER */"));
        let original = scan(&input[..]).unwrap();
        assert_eq!(
            (fixed.tables, fixed.views, fixed.rows),
            (original.tables, original.views, original.rows)
        );
    }

    #[test]
    fn rewrite_strips_mariadb_sandbox_line() {
        let input = fixture_bytes("mariadb11.sql");
        let s = scan(&input[..]).unwrap();
        assert!(s.sandbox_line);
        assert!(s.completed);
        assert_eq!(s.tables, ["users"]);
        assert_eq!(s.views, ["active_users"]);
        assert_eq!(s.rows["users"], RowCount::Exact(3));
        assert_eq!(s.definers, ["root@localhost"]);
        let rules = FixRules {
            strip_sandbox: true,
            ..FixRules::default()
        };
        let mut out = Vec::new();
        let report = rewrite(&input[..], &mut out, &rules).unwrap();
        assert!(report.sandbox);
        let first_line = input.iter().position(|&b| b == b'\n').unwrap() + 1;
        assert_eq!(out, input[first_line..]);
    }

    #[test]
    fn definers_only_in_statement_headers() {
        let rules = FixRules {
            strip_definers: true,
            ..FixRules::default()
        };
        let fixed = |input: &str| {
            let mut out = Vec::new();
            let report = rewrite(input.as_bytes(), &mut out, &rules).unwrap();
            (String::from_utf8(out).unwrap(), report.definers)
        };
        let body = "DELIMITER ;;\nCREATE PROCEDURE `p`() BEGIN DECLARE definer TEXT; \
                    SET definer = 'x'; UPDATE `t` SET definer = CURRENT_USER(); END;;\nDELIMITER ;\n";
        assert_eq!(fixed(body), (body.to_string(), 0));
        assert!(scan(body.as_bytes()).unwrap().definers.is_empty());

        let headed = "CREATE DEFINER=`a`@`b` PROCEDURE `p`() SET definer = 'x';\n\
                      ALTER ALGORITHM=MERGE DEFINER = 'c'@'%' SQL SECURITY INVOKER VIEW `v` AS SELECT 1;\n";
        let expected = "CREATE  PROCEDURE `p`() SET definer = 'x';\n\
                        ALTER ALGORITHM=MERGE  SQL SECURITY INVOKER VIEW `v` AS SELECT 1;\n";
        assert_eq!(fixed(headed), (expected.to_string(), 2));
        assert_eq!(scan(headed.as_bytes()).unwrap().definers, ["a@b", "c@%"]);

        for odd in [
            "DEFINER = DEFINER = x;\n",
            "CREATE DEFINER = DEFINER = x VIEW `v` AS SELECT 1;\n",
        ] {
            assert_eq!(fixed(odd).1, 1, "{odd}");
            scan(odd.as_bytes()).unwrap();
        }
    }

    #[test]
    fn sequences_count_as_tables() {
        let input = "CREATE SEQUENCE `s` start with 1 minvalue 1 maxvalue 9223372036854775806 \
                     increment by 1 cache 1000 nocycle ENGINE=InnoDB;\nSELECT SETVAL(`s`, 1001, 0);\n\
                     CREATE TABLE `t` (`id` int);\n";
        let s = scan(input.as_bytes()).unwrap();
        assert_eq!(s.tables, ["s", "t"]);
        assert!(!s.rows.contains_key("s"), "a sequence has no rows to count");
        assert_eq!(s.rows["t"], RowCount::Exact(0));
    }

    #[test]
    fn qualified_names_name_their_database() {
        let input = "INSERT INTO other.t VALUES (1);\nCREATE TABLE `x`.`t2` (`id` int);\n\
                     REPLACE INTO `y`.t3 VALUES (1);\nCREATE PROCEDURE z.p() SELECT 1;\n\
                     INSERT INTO `t4` VALUES (1);\nCREATE TABLE `t5` (`id` int);\n";
        let s = scan(input.as_bytes()).unwrap();
        assert_eq!(s.databases, ["other", "x", "y", "z"]);
        assert_eq!(s.rows["t"], RowCount::Exact(1));
        assert_eq!(s.tables, ["t2", "t5"]);
    }

    #[test]
    fn rewrite_without_rules_is_identity() {
        for name in FIXTURES {
            let input = fixture_bytes(name);
            let mut out = Vec::new();
            let report = rewrite(&input[..], &mut out, &FixRules::default()).unwrap();
            assert!(out == input, "{name}");
            assert_eq!(report, FixReport::default());
            let crlf = String::from_utf8(input.clone())
                .unwrap()
                .replace('\n', "\r\n");
            let lf = scan(&input[..]).unwrap();
            assert_eq!(scan(crlf.as_bytes()).unwrap(), lf, "{name} with CRLF");
        }
    }
}
