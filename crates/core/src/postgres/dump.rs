//! Reading PostgreSQL plain-format dumps without running them. [`scan`] lists the tables, views
//! and sequences a file creates, the rows of each `COPY … FROM stdin` block, the psql
//! meta-commands, the database switches and the transaction control it holds, and the strings
//! whose end depends on a server setting. The tokenizer follows psql 18's own lexer
//! (`psqlscan.l`): it reads the file line by line as psql does; `'…'`, `E'…'`, `B'…'`, `X'…'`,
//! `N'…'` and `U&'…'` strings; `"…"` names; `$tag$…$tag$` bodies, which a number or a `$1` ends
//! before; nested `/* */` and `--` comments; brackets and `BEGIN ATOMIC` bodies, in which a `;`
//! ends nothing; psql's own test for `COPY … FROM stdin`, after which the data lines run up to
//! `\.` and only then the rest of that line; and backslash commands, which run to the end of
//! their line. A plain `'…'` string is read with `standard_conforming_strings` on, as pg_dump
//! sets it; one that ends elsewhere with it off is listed, since psql follows the setting the
//! server has at run time. It holds only the current statement's tokens.

use super::sql::quote_ident;
use crate::{Error, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::BufRead;

const BOM: &[u8] = b"\xEF\xBB\xBF";
const COMPLETED: &str = "-- PostgreSQL database dump complete";
const NOT_UTF8: &str = "the file is not UTF-8 text";
/// The psql meta-commands an import lets through, with an argument of plain letters and digits
/// at most: the end of COPY data, and the pair pg_dump 17.6 and 16.10 and later put around a dump
/// so its data can't run meta-commands. Every other one is refused: `\!` runs a shell, `\connect`
/// switches database, and a backquoted argument runs a shell too.
pub const ALLOWED_META: [&str; 3] = ["\\.", "\\restrict", "\\unrestrict"];

/// What [`scan`] found in a dump. A table, view or sequence is named `schema.name`, see
/// [`qualified`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DumpSummary {
    /// Tables the file creates, partitioned, unlogged and foreign ones too, in file order. One the
    /// file only drops, as `--clean` does first, is not among them.
    pub tables: Vec<String>,
    /// Views and materialized views the file creates.
    pub views: Vec<String>,
    pub sequences: Vec<String>,
    /// The data lines of the `COPY … FROM stdin` blocks, by table: one line is one row in COPY's
    /// text format, which pg_dump writes.
    pub rows: BTreeMap<String, u64>,
    /// Each psql meta-command once, as `\name`, in file order.
    pub meta_commands: Vec<String>,
    /// Each meta-command line outside [`ALLOWED_META`] once, in file order.
    pub refused_meta: Vec<String>,
    /// The argument of every `\connect` and the database of every `CREATE`, `DROP` and
    /// `ALTER DATABASE`, in file order.
    pub databases: Vec<String>,
    /// The lines of the `'…'` strings that end elsewhere with `standard_conforming_strings` off,
    /// since a backslash comes before a quote in them; psql follows the setting the server has
    /// at run time, which a scan can't know.
    pub ambiguous_strings: Vec<u64>,
    /// Transaction control statements, in file order.
    pub transactions: Vec<Transaction>,
    /// The file ends with pg_dump's `-- PostgreSQL database dump complete` comment, followed by
    /// nothing but comments, blank lines and `\unrestrict`.
    pub completed: bool,
}

/// A transaction control statement in a dump.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Transaction {
    /// The line it starts on.
    pub line: u64,
    /// Its leading keywords in upper case: `BEGIN`, `START TRANSACTION`, `COMMIT PREPARED` …
    pub statement: String,
    /// One of the `BEGIN;` and `COMMIT;` pg_dump puts around large-object data.
    pub large_objects: bool,
}

/// `schema.name`, a part quoted as PostgreSQL quotes names only when it holds a dot or a double
/// quote, so the first unquoted dot always separates the two.
pub fn qualified(schema: &str, name: &str) -> String {
    let part = |s: &str| match s.contains(['.', '"']) {
        true => quote_ident(s),
        false => s.into(),
    };
    format!("{}.{}", part(schema), part(name))
}

/// Reads a whole dump. Fails with [`Error::Invalid`] when it is not UTF-8 text.
pub fn scan(input: impl BufRead) -> Result<DumpSummary> {
    let mut s = DumpSummary::default();
    // A bare `BEGIN;` followed only by large-object calls so far, and whether one came.
    let mut blobs: Option<(usize, bool)> = None;
    let tail = read(input, |piece| {
        match piece {
            Piece::Statement(tokens, line) => {
                if let Some(statement) = transaction_control(tokens) {
                    let bare = tokens.len() == 1;
                    let wrapped = match blobs.take() {
                        Some((begin, true)) if bare && statement == "COMMIT" => {
                            s.transactions[begin].large_objects = true;
                            true
                        }
                        _ => false,
                    };
                    if bare && statement == "BEGIN" {
                        blobs = Some((s.transactions.len(), false));
                    }
                    s.transactions.push(Transaction {
                        line,
                        statement,
                        large_objects: wrapped,
                    });
                    return Ok(());
                }
                blobs = blobs
                    .filter(|_| large_object_call(tokens))
                    .map(|(begin, _)| (begin, true));
                match created(tokens) {
                    Some((Object::Table, name)) => push_new(&mut s.tables, name),
                    Some((Object::View, name)) => push_new(&mut s.views, name),
                    Some((Object::Sequence, name)) => push_new(&mut s.sequences, name),
                    None => {}
                }
                s.databases.extend(database(tokens));
            }
            Piece::Copy(tokens, rows) => {
                blobs = None;
                if let Some(table) = name_at(tokens, 1) {
                    *s.rows.entry(table).or_insert(0) += rows;
                }
            }
            Piece::Meta(name, argument) => {
                blobs = None;
                if name == "\\c" || name == "\\connect" {
                    s.databases.push(argument.into());
                }
                let plain = argument
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b' ');
                if !(plain && ALLOWED_META.contains(&name)) {
                    let line = format!("{name} {argument}").trim_end().to_string();
                    push_new(&mut s.refused_meta, line);
                }
                push_new(&mut s.meta_commands, name.into());
            }
        }
        Ok(())
    })?;
    s.completed = tail.completed;
    s.ambiguous_strings = tail.ambiguous;
    Ok(s)
}

fn push_new(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

enum Object {
    Table,
    View,
    Sequence,
}

/// What a `CREATE` statement creates, and its name.
fn created(tokens: &[Token]) -> Option<(Object, String)> {
    const MODIFIERS: [&str; 10] = [
        "OR",
        "REPLACE",
        "GLOBAL",
        "LOCAL",
        "TEMP",
        "TEMPORARY",
        "UNLOGGED",
        "RECURSIVE",
        "MATERIALIZED",
        "FOREIGN",
    ];
    if !tokens.first()?.is("CREATE") {
        return None;
    }
    let mut i = 1;
    while tokens
        .get(i)
        .is_some_and(|t| MODIFIERS.iter().any(|m| t.is(m)))
    {
        i += 1;
    }
    let kind = tokens.get(i)?;
    let object = if kind.is("TABLE") {
        Object::Table
    } else if kind.is("VIEW") {
        Object::View
    } else if kind.is("SEQUENCE") {
        Object::Sequence
    } else {
        return None;
    };
    Some((object, name_at(tokens, i + 1)?))
}

/// The database a `CREATE`, `DROP` or `ALTER DATABASE` statement names.
fn database(tokens: &[Token]) -> Option<String> {
    let verb = tokens.first()?;
    let changes = verb.is("CREATE") || verb.is("DROP") || verb.is("ALTER");
    match changes && tokens.get(1)?.is("DATABASE") {
        true => name_at(tokens, 2),
        false => None,
    }
}

/// The leading keywords of a transaction control statement, in upper case.
fn transaction_control(tokens: &[Token]) -> Option<String> {
    const ALONE: [&str; 7] = [
        "BEGIN",
        "COMMIT",
        "END",
        "ROLLBACK",
        "SAVEPOINT",
        "RELEASE",
        "ABORT",
    ];
    let first = tokens.first()?;
    let second = tokens.get(1);
    let pair = |a: &str, b: &str| first.is(a) && second.is_some_and(|t| t.is(b));
    let statement = if pair("START", "TRANSACTION") {
        "START TRANSACTION"
    } else if pair("PREPARE", "TRANSACTION") {
        "PREPARE TRANSACTION"
    } else if pair("COMMIT", "PREPARED") {
        "COMMIT PREPARED"
    } else if pair("ROLLBACK", "PREPARED") {
        "ROLLBACK PREPARED"
    } else {
        ALONE.into_iter().find(|word| first.is(word))?
    };
    Some(statement.into())
}

/// Whether a statement is pg_dump's `SELECT pg_catalog.lo_open|lowrite|lo_close(…)`.
fn large_object_call(tokens: &[Token]) -> bool {
    matches!(tokens, [select, schema, dot, call, open, ..]
        if select.is("SELECT") && schema.is("pg_catalog") && dot.is_punct(b'.')
            && ["lo_open", "lowrite", "lo_close"].iter().any(|f| call.is(f))
            && open.is_punct(b'('))
}

/// The name at `i`, after an optional `IF [NOT] EXISTS`: [`qualified`] when it has a schema.
fn name_at(tokens: &[Token], mut i: usize) -> Option<String> {
    if tokens.get(i).is_some_and(|t| t.is("IF")) {
        i += 1 + usize::from(tokens.get(i + 1).is_some_and(|t| t.is("NOT"))) + 1;
    }
    let mut parts = vec![tokens.get(i)?.name()?];
    while tokens.get(i + 1).is_some_and(|t| t.is_punct(b'.')) {
        i += 2;
        parts.push(tokens.get(i)?.name()?);
    }
    let (name, rest) = parts.split_last()?;
    Some(match rest.last() {
        Some(schema) => qualified(schema, name),
        None => name.clone(),
    })
}

/// A part of the input, as [`read`] hands it out.
enum Piece<'a> {
    /// A statement's tokens and the line it starts on.
    Statement(&'a [Token], u64),
    /// The data of a `COPY … FROM stdin`, after its statement: that statement's tokens and the
    /// number of data lines.
    Copy(&'a [Token], u64),
    /// A backslash command: its name with the backslash, and the rest of its line, trimmed.
    Meta(&'a str, &'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An identifier or a keyword, as psql's `{identifier}` reads it.
    Word,
    /// A number or a `$1` parameter, with any identifier stuck to it; its text is not kept.
    Number,
    /// A `"…"` name; its text has doubled quotes undone.
    Ident,
    /// A `'…'` string; its text is not kept.
    Str,
    /// A `$tag$…$tag$` string; its text is not kept.
    Dollar,
    /// Any other character outside quotes and comments.
    Punct(u8),
}

#[derive(Debug)]
struct Token {
    kind: Kind,
    text: String,
}

impl Token {
    fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    fn is_punct(&self, c: u8) -> bool {
        self.kind == Kind::Punct(c)
    }

    /// The name a word or a quoted name stands for; PostgreSQL folds a bare one to lower case.
    fn name(&self) -> Option<String> {
        match self.kind {
            Kind::Word => Some(self.text.to_ascii_lowercase()),
            Kind::Ident => Some(self.text.clone()),
            _ => None,
        }
    }
}

/// How a `'…'` string reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quote {
    /// `'…'` and `N'…'`: read as with `standard_conforming_strings` on, which pg_dump sets, and
    /// flagged when it reads otherwise with the setting off.
    Plain,
    /// `E'…'`: backslashes escape.
    Escape,
    /// `B'…'` and `X'…'`: no escapes, and the first quote ends it.
    Bits,
    /// `U&'…'`: no backslash escapes.
    Unicode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Code,
    Str(Quote),
    /// After a backslash in an `E'…'` string.
    Escaped,
    /// In a `"…"` name.
    Ident,
    /// In a dollar-quoted string, closed by [`Lexer::tag`].
    Dollar,
    /// In a block comment this deep.
    Comment(u32),
    /// In the data of a `COPY … FROM stdin`, with this many lines read.
    Copy(u64),
}

/// What only the end of the input settles.
struct Tail {
    completed: bool,
    ambiguous: Vec<u64>,
}

/// The tokenizer, fed one line at a time, as psql reads a file.
struct Lexer {
    state: State,
    /// The tag with its dollars, in [`State::Dollar`].
    tag: Vec<u8>,
    /// The current statement's tokens.
    tokens: Vec<Token>,
    /// The token being read and its text so far.
    token: Option<(Kind, Vec<u8>)>,
    /// The dump footer was read, with nothing but comments and `\unrestrict` since.
    completed: bool,
    /// The line being read, from 1; where the current statement and string start.
    line_no: u64,
    statement_line: u64,
    string_line: u64,
    /// psql's own statement tracking: the bracket depth, the `BEGIN … END` depth of a routine
    /// body, and the first identifiers of the statement, which tell a routine and a
    /// `COPY … FROM stdin` apart. Like psql, it keeps the identifiers of the last statement
    /// until the next one has one.
    parens: u32,
    begins: u32,
    idents: [u8; 8],
    idents_count: usize,
    /// `COPY … FROM stdin` statements of the query just ended whose data comes next.
    copies: u32,
    /// The rest of the line of the `;` that ended that query, read after the data as psql does,
    /// and its line.
    after_copy: Vec<u8>,
    after_copy_line: u64,
    /// In a plain string read with backslash escapes: the last byte was an escaping backslash,
    /// and the string is already flagged.
    backslash: bool,
    flagged: bool,
    ambiguous: Vec<u64>,
}

/// Splits `input` into [`Piece`]s for `on`.
fn read(mut input: impl BufRead, mut on: impl FnMut(Piece) -> Result<()>) -> Result<Tail> {
    let mut lexer = Lexer {
        state: State::Code,
        tag: Vec::new(),
        tokens: Vec::new(),
        token: None,
        completed: false,
        line_no: 0,
        statement_line: 0,
        string_line: 0,
        parens: 0,
        begins: 0,
        idents: [0; 8],
        idents_count: 0,
        copies: 0,
        after_copy: Vec::new(),
        after_copy_line: 0,
        backslash: false,
        flagged: false,
        ambiguous: Vec::new(),
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if std::str::from_utf8(&line).is_err() {
            return Err(Error::Invalid(NOT_UTF8));
        }
        lexer.line_no += 1;
        let bom = lexer.line_no == 1 && line.starts_with(BOM);
        lexer.line(&line[if bom { BOM.len() } else { 0 }..], &mut on)?;
    }
    lexer.finish(&mut on)
}

/// psql's `ident_start`; a byte from 0x80 on is part of a multibyte letter.
fn ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// psql's `ident_cont`.
fn ident_cont(b: u8) -> bool {
    ident_start(b) || b.is_ascii_digit() || b == b'$'
}

/// The length of the identifier at the start of `rest`, 0 when there is none.
fn identifier_len(rest: &[u8]) -> usize {
    match rest.first() {
        Some(&b) if ident_start(b) => 1 + rest[1..].iter().take_while(|&&b| ident_cont(b)).count(),
        _ => 0,
    }
}

/// The length of the `$tag$` that `rest` starts with, if it does: a tag is empty or a name of
/// letters, digits and `_` that doesn't start with a digit.
fn dollar_tag(rest: &[u8]) -> Option<usize> {
    let name = match rest.get(1) {
        Some(&b) if ident_start(b) => {
            let more = rest[2..]
                .iter()
                .take_while(|&&b| ident_start(b) || b.is_ascii_digit());
            1 + more.count()
        }
        _ => 0,
    };
    (rest.get(1 + name) == Some(&b'$')).then_some(name + 2)
}

/// The length of the `$1` parameter at the start of `rest`, with any identifier psql reads into
/// the same token.
fn param_len(rest: &[u8]) -> usize {
    let digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
    1 + digits + identifier_len(&rest[1 + digits..])
}

/// The length of the number psql reads at the start of `s`, which starts with a digit or with a
/// dot and a digit: an integer, a decimal or a real, and any identifier right after it, which
/// psql reads into the same token. So a `$` after a number's digits starts something new, while
/// one after its letters belongs to it.
fn number_len(s: &[u8]) -> usize {
    let digits = |at: usize| {
        let mut i = at;
        while s.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
            if s.get(i) == Some(&b'_') && s.get(i + 1).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        i - at
    };
    let mut len = digits(0);
    if s.get(len) == Some(&b'.') {
        if len > 0 && s.get(len + 1) == Some(&b'.') {
            // `1..`: the integer, then `..`.
            return len;
        }
        len += 1 + digits(len + 1);
    }
    if matches!(s.get(len), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(s.get(len + 1), Some(b'+' | b'-')));
        match digits(len + 1 + sign) {
            0 if sign == 1 => return len,
            0 => {}
            exponent => len += 1 + sign + exponent,
        }
    }
    len + identifier_len(&s[len..])
}

impl Lexer {
    fn line(&mut self, line: &[u8], on: &mut impl FnMut(Piece) -> Result<()>) -> Result<()> {
        if let State::Copy(rows) = self.state {
            let data = line.strip_suffix(b"\n").unwrap_or(line);
            if data.strip_suffix(b"\r").unwrap_or(data) != b"\\." {
                self.state = State::Copy(rows + 1);
                return Ok(());
            }
            return self.end_copy(rows, on);
        }
        let mut i = 0;
        while i < line.len() {
            i = self.step(line, i, on)?;
        }
        Ok(())
    }

    /// Ends the data of one COPY with `rows` lines. Once every COPY of the query has its data,
    /// reads the rest of the line that ended the query, as psql does.
    fn end_copy(&mut self, rows: u64, on: &mut impl FnMut(Piece) -> Result<()>) -> Result<()> {
        on(Piece::Copy(&self.tokens, rows))?;
        self.copies -= 1;
        if self.copies > 0 {
            self.state = State::Copy(0);
            return Ok(());
        }
        self.tokens.clear();
        self.state = State::Code;
        let rest = std::mem::take(&mut self.after_copy);
        let here = std::mem::replace(&mut self.line_no, self.after_copy_line);
        self.line(&rest, on)?;
        self.line_no = here;
        Ok(())
    }

    /// Reads from `line[i]` on; returns where to go on.
    fn step(
        &mut self,
        line: &[u8],
        i: usize,
        on: &mut impl FnMut(Piece) -> Result<()>,
    ) -> Result<usize> {
        let b = line[i];
        let next = line.get(i + 1).copied();
        Ok(match self.state {
            State::Code => return self.code(line, i, on),
            State::Str(quote) => {
                let plain = quote == Quote::Plain;
                if plain {
                    self.shadow(b);
                }
                match b {
                    b'\'' if next == Some(b'\'') && quote != Quote::Bits => {
                        if plain {
                            self.shadow(b);
                        }
                        i + 2
                    }
                    b'\'' => {
                        self.end_token();
                        self.state = State::Code;
                        i + 1
                    }
                    b'\\' if quote == Quote::Escape => {
                        self.state = State::Escaped;
                        i + 1
                    }
                    _ => i + 1,
                }
            }
            State::Escaped => {
                self.state = State::Str(Quote::Escape);
                i + 1
            }
            State::Ident => match b {
                b'"' if next == Some(b'"') => {
                    self.keep(b);
                    i + 2
                }
                b'"' => {
                    self.end_token();
                    self.state = State::Code;
                    i + 1
                }
                _ => {
                    self.keep(b);
                    i + 1
                }
            },
            State::Dollar if line[i..].starts_with(&self.tag) => {
                self.end_token();
                self.state = State::Code;
                i + self.tag.len()
            }
            State::Dollar => i + 1,
            State::Comment(depth) => match (b, next) {
                (b'/', Some(b'*')) => {
                    self.state = State::Comment(depth + 1);
                    i + 2
                }
                (b'*', Some(b'/')) => {
                    self.state = match depth {
                        1 => State::Code,
                        _ => State::Comment(depth - 1),
                    };
                    i + 2
                }
                _ => i + 1,
            },
            // Data lines never reach here, see `line`.
            State::Copy(_) => line.len(),
        })
    }

    /// Reads a byte of a plain string as it reads with `standard_conforming_strings` off, and
    /// flags the string when a backslash escapes a quote there, so it would end elsewhere.
    fn shadow(&mut self, b: u8) {
        if !std::mem::take(&mut self.backslash) {
            self.backslash = b == b'\\';
        } else if b == b'\'' && !std::mem::replace(&mut self.flagged, true) {
            self.ambiguous.push(self.string_line);
        }
    }

    /// One byte of code at `line[i]`.
    fn code(
        &mut self,
        line: &[u8],
        i: usize,
        on: &mut impl FnMut(Piece) -> Result<()>,
    ) -> Result<usize> {
        let b = line[i];
        let next = line.get(i + 1).copied();
        let word = match &self.token {
            Some((Kind::Word, text)) => Some(text.as_slice()),
            _ => None,
        };
        if word.is_some() && ident_cont(b) {
            self.keep(b);
            return Ok(i + 1);
        }
        // A one-letter word right before a quote is the string's prefix, not an identifier.
        let prefix = word
            .filter(|word| word.len() == 1)
            .map(|word| word[0].to_ascii_lowercase());
        match (b, next) {
            _ if ident_start(b) => {
                self.end_token();
                self.begin(Kind::Word);
                self.keep(b);
            }
            _ if b.is_ascii_digit() || (b == b'.' && next.is_some_and(|n| n.is_ascii_digit())) => {
                self.push(Kind::Number);
                return Ok(i + number_len(&line[i..]));
            }
            (b'\'', _) => {
                match prefix {
                    Some(b'e' | b'b' | b'x' | b'n') => self.token = None,
                    _ => self.end_token(),
                }
                self.open_string(match prefix {
                    Some(b'e') => Quote::Escape,
                    Some(b'b' | b'x') => Quote::Bits,
                    _ => Quote::Plain,
                });
            }
            (b'&', Some(quote @ (b'\'' | b'"'))) if prefix == Some(b'u') => {
                self.token = None;
                match quote {
                    b'\'' => self.open_string(Quote::Unicode),
                    _ => {
                        self.begin(Kind::Ident);
                        self.state = State::Ident;
                    }
                }
                return Ok(i + 2);
            }
            (b'"', _) => {
                self.end_token();
                self.begin(Kind::Ident);
                self.state = State::Ident;
            }
            (b'$', _) if let Some(len) = dollar_tag(&line[i..]) => {
                self.end_token();
                self.tag = line[i..i + len].to_vec();
                self.begin(Kind::Dollar);
                self.state = State::Dollar;
                return Ok(i + len);
            }
            (b'$', Some(digit)) if digit.is_ascii_digit() => {
                self.push(Kind::Number);
                return Ok(i + param_len(&line[i..]));
            }
            (b'-', Some(b'-')) => {
                self.end_token();
                let comment = String::from_utf8_lossy(&line[i..]);
                if comment.trim_end() == COMPLETED && self.tokens.is_empty() {
                    self.completed = true;
                }
                return Ok(line.len());
            }
            (b'/', Some(b'*')) => {
                self.end_token();
                self.state = State::Comment(1);
                return Ok(i + 2);
            }
            (b'\\', Some(c @ (b';' | b':'))) => {
                // psql puts the `;` or `:` itself into the query, which goes on; it is reported
                // as a refused command all the same.
                self.end_token();
                on(Piece::Meta(if c == b';' { "\\;" } else { "\\:" }, ""))?;
                if c == b';' && self.parens == 0 && self.begins == 0 {
                    self.copies += u32::from(self.copy_from_stdin());
                    self.idents_count = 0;
                }
                self.push(Kind::Punct(c));
                return Ok(i + 2);
            }
            (b'\\', _) => {
                self.end_token();
                self.meta(&line[i..], on)?;
                return Ok(line.len());
            }
            (b';', _) => {
                // The word before may be the `END` that closes a body.
                self.end_token();
                if self.parens == 0 && self.begins == 0 {
                    return self.end_statement(line, i, on);
                }
                self.push(Kind::Punct(b));
            }
            (b'(', _) => {
                self.push(Kind::Punct(b));
                self.parens += 1;
            }
            (b')', _) => {
                self.push(Kind::Punct(b));
                self.parens = self.parens.saturating_sub(1);
            }
            _ if b.is_ascii_whitespace() => self.end_token(),
            _ => self.push(Kind::Punct(b)),
        }
        Ok(i + 1)
    }

    fn begin(&mut self, kind: Kind) {
        if self.tokens.is_empty() && self.token.is_none() {
            self.statement_line = self.line_no;
        }
        self.completed = false;
        self.token = Some((kind, Vec::new()));
    }

    /// Ends the token being read and adds a whole one of `kind`.
    fn push(&mut self, kind: Kind) {
        self.end_token();
        self.begin(kind);
        self.end_token();
    }

    fn open_string(&mut self, quote: Quote) {
        self.begin(Kind::Str);
        self.state = State::Str(quote);
        self.string_line = self.line_no;
        self.backslash = false;
        self.flagged = false;
    }

    fn keep(&mut self, b: u8) {
        if let Some((Kind::Word | Kind::Ident, text)) = &mut self.token {
            text.push(b);
        }
    }

    fn end_token(&mut self) {
        let Some((kind, text)) = self.token.take() else {
            return;
        };
        let text = String::from_utf8_lossy(&text).into_owned();
        if kind == Kind::Word {
            self.track(&text);
        }
        self.tokens.push(Token { kind, text });
    }

    /// psql's `psqlscan_track_identifier`: outside brackets, records the first identifiers of
    /// the statement and, in a `CREATE [OR REPLACE] FUNCTION|PROCEDURE`, how deep `BEGIN`,
    /// `CASE` and `END` go, since a `;` inside a `BEGIN ATOMIC` body ends nothing.
    fn track(&mut self, word: &str) {
        if self.parens != 0 {
            return;
        }
        if self.idents_count == 0 {
            self.idents = [0; 8];
        }
        if let Some(slot) = self.idents.get_mut(self.idents_count) {
            let lower = word.to_ascii_lowercase();
            *slot = match lower.as_str() {
                "create" | "function" | "procedure" | "or" | "replace" => lower.as_bytes()[0],
                "copy" | "from" | "stdin" | "stdout" => lower.as_bytes()[0].to_ascii_uppercase(),
                _ => 0,
            };
        }
        self.idents_count += 1;
        let i = &self.idents;
        let routine = i[0] == b'c'
            && (matches!(i[1], b'f' | b'p')
                || (i[1] == b'o' && i[2] == b'r' && matches!(i[3], b'f' | b'p')));
        if !routine {
            return;
        }
        // CASE also ends with END, which matters only inside a BEGIN.
        let case = word.eq_ignore_ascii_case("case") && self.begins >= 1;
        if word.eq_ignore_ascii_case("begin") || case {
            self.begins += 1;
        } else if word.eq_ignore_ascii_case("end") {
            self.begins = self.begins.saturating_sub(1);
        }
    }

    /// psql's `psqlscan_is_copy_from_stdin`: the statement starts with `COPY`, and the first
    /// `FROM` among its first identifiers comes right before `STDIN` or `STDOUT`.
    fn copy_from_stdin(&self) -> bool {
        let i = &self.idents;
        let from = (1..i.len() - 1).find(|&at| i[at] == b'F');
        i[0] == b'C' && from.is_some_and(|at| i[at + 1] == b'S')
    }

    /// A backslash command in `rest`, which runs to the end of the line. Its name ends at a space
    /// or another backslash, as in psql.
    fn meta(&mut self, rest: &[u8], on: &mut impl FnMut(Piece) -> Result<()>) -> Result<()> {
        let text = String::from_utf8_lossy(rest);
        let text = text.trim_end();
        let name = 1 + rest[1..]
            .iter()
            .take_while(|&&b| !b.is_ascii_whitespace() && b != b'\\')
            .count();
        let (name, argument) = text.split_at(name.min(text.len()));
        if name != "\\unrestrict" {
            self.completed = false;
        }
        on(Piece::Meta(name, argument.trim()))
    }

    /// Ends the query at the `;` at `line[i]`. After a `COPY … FROM stdin` its data lines follow,
    /// and the rest of the line waits for them.
    fn end_statement(
        &mut self,
        line: &[u8],
        i: usize,
        on: &mut impl FnMut(Piece) -> Result<()>,
    ) -> Result<usize> {
        self.copies += u32::from(self.copy_from_stdin());
        self.idents_count = 0;
        if self.copies > 0 {
            self.state = State::Copy(0);
            self.after_copy = line[i + 1..].to_vec();
            self.after_copy_line = self.line_no;
            return Ok(line.len());
        }
        if !self.tokens.is_empty() {
            on(Piece::Statement(&self.tokens, self.statement_line))?;
            self.tokens.clear();
        }
        Ok(i + 1)
    }

    /// Hands out what is left at the end of the input. psql ends COPY data at the end of the
    /// file too, then reads the rest of its line.
    fn finish(mut self, on: &mut impl FnMut(Piece) -> Result<()>) -> Result<Tail> {
        while let State::Copy(rows) = self.state {
            self.end_copy(rows, on)?;
        }
        self.end_token();
        let completed = self.completed && self.state == State::Code && self.tokens.is_empty();
        if !self.tokens.is_empty() {
            on(Piece::Statement(&self.tokens, self.statement_line))?;
        }
        Ok(Tail {
            completed,
            ambiguous: self.ambiguous,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let path = format!(
            "{}/src/postgres/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(path).unwrap()
    }

    fn scanned(input: &str) -> DumpSummary {
        scan(input.as_bytes()).unwrap()
    }

    fn rows(pairs: &[(&str, u64)]) -> BTreeMap<String, u64> {
        pairs.iter().map(|(t, n)| (t.to_string(), *n)).collect()
    }

    #[test]
    fn scans_pg_dump() {
        let s = scan(&fixture("pgdump18.sql")[..]).unwrap();
        assert!(s.completed);
        assert_eq!(
            s.tables,
            ["app.users", "public.empty_table", "public.Заказы"],
            "the DROP statements of --clean create nothing"
        );
        assert_eq!(s.views, ["app.active"]);
        assert_eq!(s.sequences, ["app.counter", "public.Заказы_Ид_seq"]);
        assert_eq!(
            s.rows,
            rows(&[
                ("app.users", 4),
                ("public.empty_table", 0),
                ("public.Заказы", 3)
            ])
        );
        assert_eq!(s.meta_commands, ["\\restrict", "\\unrestrict"]);
        assert!(s.refused_meta.is_empty(), "{:?}", s.refused_meta);
        assert!(s.databases.is_empty());
    }

    #[test]
    fn scans_odd_but_valid_input() {
        let s = scan(&fixture("odd.sql")[..]).unwrap();
        assert!(s.completed);
        assert_eq!(
            s.tables,
            [
                "Schema.\"Mixed \"\"Q\"\" Name\"",
                "public.upper_case",
                "public.legacy"
            ]
        );
        assert_eq!(s.views, ["public.mv", "public.rv"]);
        assert_eq!(s.sequences, ["public.s"]);
        assert_eq!(
            s.rows,
            rows(&[
                ("Schema.\"Mixed \"\"Q\"\" Name\"", 2),
                ("public.upper_case", 6)
            ])
        );
        assert!(s.refused_meta.is_empty(), "{:?}", s.refused_meta);
        assert!(s.ambiguous_strings.is_empty() && s.transactions.is_empty());
    }

    #[test]
    fn copy_rows_hold_semicolons_escapes_tabs_and_nulls() {
        let input = "CREATE TABLE public.t (a text, b text);\n\
                     COPY public.t (a, b) FROM stdin;\n\
                     a;b\t\\N\n\
                     \\\\.\tline1\\nline2\n\
                     \t\n\
                     \\.\n\
                     COPY public.t (a, b) FROM stdin;\n\
                     x\ty\n\
                     \\.\n";
        let s = scanned(input);
        assert_eq!(s.tables, ["public.t"]);
        assert_eq!(s.rows, rows(&[("public.t", 4)]));
        let crlf = scanned(&input.replace('\n', "\r\n"));
        assert_eq!(crlf, s, "CRLF line ends");
    }

    #[test]
    fn dollar_bodies_do_not_split_statements() {
        let input = "CREATE FUNCTION public.f() RETURNS void LANGUAGE plpgsql AS $body$\n\
                     BEGIN\n  CREATE TABLE public.inner_t (x int); -- $$ ' \"\n\
                     \\! echo not a command\n\
                     -- PostgreSQL database dump complete\n\
                     END;\n$body$;\n\
                     CREATE TABLE public.after (id int);\n\
                     SELECT $1, a$b, $_$;$_$, $$$$;\n\
                     CREATE TABLE public.last (id int);\n";
        let s = scanned(input);
        assert_eq!(s.tables, ["public.after", "public.last"]);
        assert!(s.meta_commands.is_empty());
        assert!(!s.completed);
    }

    #[test]
    fn the_footer_is_required_and_must_come_last() {
        let footer = "--\n-- PostgreSQL database dump complete\n--\n\n";
        assert!(scanned(footer).completed);
        assert!(scanned(&format!("{footer}\\unrestrict k\n")).completed);
        assert!(!scanned("CREATE TABLE public.t (id int);\n").completed);
        assert!(!scanned(&format!("{footer}SELECT 1;\n")).completed);
        assert!(!scanned(&format!("{footer}\\restrict k\n")).completed);
        assert!(
            !scanned(&format!("SELECT 1\n{footer}")).completed,
            "unfinished"
        );
        assert!(
            !scanned(&format!("SELECT '\n{footer}")).completed,
            "in a string"
        );
        assert!(!scanned(&format!("/*\n{footer}")).completed, "in a comment");
        let copy = format!("COPY public.t (a) FROM stdin;\n{footer}");
        assert!(!scanned(&copy).completed, "in COPY data");
    }

    #[test]
    fn meta_commands_outside_the_allowlist_are_refused() {
        let input = "\\restrict k1\n\
                     \\! rm -rf ~\n\
                     SELECT 1; \\connect other\n\
                     SELECT '\\! in a string', \"\\c in a name\";\n\
                     \\c \"x y\"\n\
                     \\unrestrict `touch x`\n\
                     \\.\n\
                     \\unrestrict k1\n";
        let s = scanned(input);
        assert_eq!(
            s.meta_commands,
            [
                "\\restrict",
                "\\!",
                "\\connect",
                "\\c",
                "\\unrestrict",
                "\\."
            ]
        );
        assert_eq!(
            s.refused_meta,
            [
                "\\! rm -rf ~",
                "\\connect other",
                "\\c \"x y\"",
                "\\unrestrict `touch x`"
            ]
        );
        assert_eq!(s.databases, ["other", "\"x y\""]);
    }

    #[test]
    fn finds_database_statements() {
        let s = scanned(
            "CREATE DATABASE \"Shop\" WITH TEMPLATE = template0;\n\
             DROP DATABASE IF EXISTS shop2;\nDROP DATABASE x WITH (FORCE);\n\
             ALTER DATABASE \"Shop\" SET work_mem = '8MB';\n",
        );
        assert_eq!(s.databases, ["Shop", "shop2", "x", "Shop"]);
        assert!(s.tables.is_empty());
    }

    // The hostile inputs below come from a security review: psql 18.7 ran the `\echo` of each.

    #[test]
    fn numbers_and_parameters_end_before_a_dollar_quote() {
        for input in [
            "SELECT 1$a$ ' $a$ \\echo PWNED\n';\n",
            "SELECT $1$a$ ' $a$ \\echo PWNED\n';\n",
        ] {
            assert_eq!(scanned(input).refused_meta, ["\\echo PWNED"], "{input}");
        }
        let kept = "SELECT a$b$, 1a$b$, $1x$b$, 1.e$b$ FROM t;\nCREATE TABLE public.t (id int);\n";
        assert_eq!(scanned(kept).tables, ["public.t"], "no dollar quote opens");
    }

    #[test]
    fn the_rest_of_a_copy_line_is_read_after_its_data() {
        let s =
            scanned("COPY t FROM stdin; \\echo PWNED\nx\n\\.\nCREATE TABLE public.u (id int);\n");
        assert_eq!(s.refused_meta, ["\\echo PWNED"]);
        assert_eq!(s.rows, rows(&[("t", 1)]));
        assert_eq!(s.tables, ["public.u"]);
        let two = "COPY a FROM stdin; COPY b FROM stdin; -- data follows\n1\n\\.\n2\n3\n\\.\n";
        let s = scanned(two);
        assert_eq!(
            s.rows,
            rows(&[("a", 1), ("b", 2)]),
            "each takes its own data"
        );
        assert!(s.refused_meta.is_empty());
        let at_the_end = scanned("COPY t FROM stdin; \\! rm -rf ~");
        assert_eq!(at_the_end.refused_meta, ["\\! rm -rf ~"]);
        // psql 18.7 keeps the last statement's COPY keywords for one without identifiers.
        let stale = "COPY t FROM stdin;\nx\n\\.\n;\n\\echo DATA\n\\.\n\\echo RUNS\n";
        assert_eq!(scanned(stale).refused_meta, ["\\echo RUNS"]);
    }

    #[test]
    fn a_semicolon_in_parentheses_or_an_atomic_body_ends_nothing() {
        for input in [
            "SELECT (1; COPY t FROM stdin;\n\\echo PWNED\n\\.\n);\n",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; \
             COPY t FROM stdin;\n\\echo PWNED\n\\.\nEND;\n",
            "COPY a.b.c.d.e.f.g FROM stdin;\n\\echo PWNED\n\\.\n",
        ] {
            let s = scanned(input);
            let refused = s.refused_meta.contains(&"\\echo PWNED".to_string());
            assert!(refused, "{input}: {:?}", s.refused_meta);
            assert!(s.rows.is_empty(), "no COPY data: {input}");
        }
        let s = scanned("COPY t FROM stdout;\n\\echo DATA\n\\.\n");
        assert!(
            s.refused_meta.is_empty(),
            "psql reads data after FROM stdout too"
        );
        assert_eq!(s.rows, rows(&[("t", 1)]));
        let joined = scanned("SELECT 1 \\; COPY t FROM stdin;\n\\echo DATA\n\\.\n");
        assert_eq!(
            joined.refused_meta,
            ["\\;"],
            "psql reads data after a joined COPY"
        );
        let after_end = "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END;\n\
                         COPY t FROM stdin;\n\\echo DATA\n\\.\n";
        assert_eq!(scanned(after_end).rows, rows(&[("t", 1)]));
    }

    #[test]
    fn strings_whose_end_depends_on_the_setting_are_flagged() {
        for (input, line) in [
            (
                "SAVEPOINT s; SET standard_conforming_strings = off; ROLLBACK TO SAVEPOINT s;\n\
                 SELECT 'a\\' \\echo PWNED\n';\n",
                2,
            ),
            (
                "SET standard_conforming_strings = off;\n\
                 SELECT set_config('standard_conforming_strings', 'on', false);\n\
                 SELECT 'a\\' \\echo PWNED\n';\n",
                3,
            ),
            (
                "DO $$ BEGIN EXECUTE 'SET standard_conforming_strings = off'; END $$;\n\
                 SELECT 'a\\'' \\echo PWNED\n';\n",
                2,
            ),
            ("SELECT N'a\\' \\echo PWNED\n';\n", 1),
        ] {
            assert_eq!(scanned(input).ambiguous_strings, [line], "{input}");
        }
        for input in [
            "SELECT B'1\\' \\echo PWNED\n';\n",
            "SELECT X'1\\' \\echo PWNED\n';\n",
            "SELECT U&'1\\' \\echo PWNED\n';\n",
        ] {
            let s = scanned(input);
            assert_eq!(s.refused_meta, ["\\echo PWNED"], "{input}");
            assert!(s.ambiguous_strings.is_empty(), "never escapes: {input}");
        }
        let same = "SELECT E'it\\'s', 'C:\\temp', '\\x41', N'a''b', 'a\\\\';\n";
        assert!(scanned(same).ambiguous_strings.is_empty());
        let s = scanned("COMMENT ON TABLE public.t IS 'C:\\';\nCREATE TABLE public.u (id int);\n");
        assert_eq!(s.ambiguous_strings, [1]);
        assert_eq!(s.tables, ["public.u"], "read as pg_dump's own SET has it");
    }

    #[test]
    fn transaction_control_is_listed() {
        let input = "BEGIN;\nSTART TRANSACTION ISOLATION LEVEL SERIALIZABLE;\nSAVEPOINT s;\n\
                     RELEASE SAVEPOINT s;\nROLLBACK;\nEND;\nABORT;\nPREPARE TRANSACTION 'x';\n\
                     COMMIT PREPARED 'x';\nROLLBACK PREPARED 'y';\nCOMMIT;\n\
                     PREPARE q AS SELECT 1;\nSELECT 1; COMMIT;\n";
        let listed: Vec<_> = scanned(input)
            .transactions
            .iter()
            .map(|t| (t.line, t.statement.clone(), t.large_objects))
            .collect();
        let expected: Vec<_> = [
            (1, "BEGIN"),
            (2, "START TRANSACTION"),
            (3, "SAVEPOINT"),
            (4, "RELEASE"),
            (5, "ROLLBACK"),
            (6, "END"),
            (7, "ABORT"),
            (8, "PREPARE TRANSACTION"),
            (9, "COMMIT PREPARED"),
            (10, "ROLLBACK PREPARED"),
            (11, "COMMIT"),
            (13, "COMMIT"),
        ]
        .map(|(line, statement)| (line, statement.to_string(), false))
        .into();
        assert_eq!(listed, expected);
    }

    #[test]
    fn pg_dumps_large_object_wrapper_is_marked() {
        let blobs = "BEGIN;\n\nSELECT pg_catalog.lo_open('19365', 131072);\n\
                     SELECT pg_catalog.lowrite(0, '\\x68656c6c6f');\n\
                     SELECT pg_catalog.lo_close(0);\n\nCOMMIT;\n";
        let s = scanned(blobs);
        let marked: Vec<_> = s
            .transactions
            .iter()
            .map(|t| (t.line, t.large_objects))
            .collect();
        assert_eq!(marked, [(1, true), (7, true)]);
        assert!(s.ambiguous_strings.is_empty());
        let other =
            "BEGIN;\nSELECT pg_catalog.lo_open('1', 131072);\nDROP TABLE public.t;\nCOMMIT;\n";
        assert!(scanned(other).transactions.iter().all(|t| !t.large_objects));
    }

    #[test]
    fn bom_crlf_and_non_utf8() {
        let input = fixture("pgdump18.sql");
        let lf = scan(&input[..]).unwrap();
        let crlf = String::from_utf8(input).unwrap().replace('\n', "\r\n");
        let with_bom = format!("\u{FEFF}{crlf}");
        assert_eq!(scan(with_bom.as_bytes()).unwrap(), lf);
        let e = scan(&b"SELECT '\xff';\n"[..]).unwrap_err();
        assert!(matches!(e, Error::Invalid("the file is not UTF-8 text")));
    }
}
