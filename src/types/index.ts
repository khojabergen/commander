export type AuthKind = "password" | "key";

export type KeyKind = "ed25519" | "rsa" | "ecdsa";

export interface HostInput {
  group_id: string | null;
  name: string;
  address: string;
  port: number;
  username: string;
  auth_kind: AuthKind;
  key_id: string | null;
  color: string | null;
  jump_host_id: string | null;
}

export interface Host extends HostInput {
  id: string;
  has_password: boolean;
  created_at: number;
  updated_at: number;
  last_connected_at: string | null;
}

export interface ForwardInput {
  name: string;
  bind_addr: string;
  bind_port: number;
  target_host: string;
  target_port: number;
  auto_start: boolean;
}

export interface Forward extends ForwardInput {
  id: string;
  host_id: string;
  sort: number;
}

export type ForwardState = "starting" | "active" | "stopped" | "error";

export interface ForwardStatus {
  id: string;
  host_id: string;
  state: ForwardState;
  reason: string | null;
  connections: number;
}

export type ForwardRow = Forward & ForwardStatus;

export interface Group {
  id: string;
  name: string;
  color: string | null;
}

export interface SshKey {
  id: string;
  name: string;
  kind: KeyKind;
  public_key: string;
  fingerprint: string;
  has_passphrase: boolean;
}

export type DbVia = "ssh" | "direct";

export type DbEngine = "mysql" | "postgres";

export interface DbConnectionInput {
  name: string;
  engine: DbEngine;
  via: DbVia;
  host_id: string | null;
  endpoint: string;
  username: string;
  database: string;
  color: string | null;
}

export interface DbConnection extends DbConnectionInput {
  id: string;
  has_password: boolean;
  created_at: number;
  updated_at: number;
}

export type Flavor = "mysql" | "mariadb" | "postgres";

export interface ServerInfo {
  flavor: Flavor;
  version: [number, number, number];
  current_user: string;
}

export interface DatabaseInfo {
  name: string;
  system: boolean;
}

export interface TableInfo {
  schema: string | null;
  name: string;
  view: boolean;
  rows_estimate: number | null;
  engine: string | null;
  collation: string | null;
  size_bytes: number | null;
}

export interface ColumnInfo {
  name: string;
  column_type: string;
  data_type: string;
  nullable: boolean;
  default: string | null;
  extra: string;
  comment: string;
  collation: string | null;
  generated: boolean;
}

export interface IndexInfo {
  name: string;
  unique: boolean;
  columns: string[];
}

export interface ForeignKey {
  name: string;
  columns: string[];
  ref_db: string;
  ref_schema: string | null;
  ref_table: string;
  ref_columns: string[];
}

export interface Structure {
  columns: ColumnInfo[];
  indexes: IndexInfo[];
  key: string[] | null;
  foreign_keys: ForeignKey[];
}

export type Cell = { kind: "null" } | { kind: "text"; text: string; truncated: boolean } | { kind: "binary"; len: number };

export interface RowsPage {
  columns: string[];
  rows: Cell[][];
  total: number;
  estimated: boolean;
  labels: Record<string, Record<string, string>>;
}

export interface TablePlace {
  db: string;
  schema: string | null;
  table: string;
  query: RowsQuery;
}

export type FilterOp = "eq" | "contains";

export interface Filter {
  column: string;
  op: FilterOp;
  value: string;
}

export interface Sort {
  column: string;
  desc: boolean;
}

export interface RowsQuery {
  page: number;
  per_page: number;
  sort: Sort | null;
  filters: Filter[];
}

export interface ColumnDef {
  name: string;
  column_type: string;
  nullable: boolean;
  default: string | null;
  auto_increment: boolean;
  on_update_current_timestamp: boolean;
  collation: string | null;
  comment: string;
}

export type DdlOp =
  | { op: "create_database"; name: string; collation: string }
  | { op: "drop_database"; name: string }
  | { op: "create_table"; db: string; schema: string | null; name: string; columns: ColumnDef[]; primary_key: string[] }
  | { op: "rename_table"; db: string; schema: string | null; from: string; to: string }
  | { op: "empty_table"; db: string; schema: string | null; name: string }
  | { op: "drop_table"; db: string; schema: string | null; name: string }
  | { op: "add_column"; db: string; schema: string | null; table: string; column: ColumnDef; after: string | null }
  | { op: "change_column"; db: string; schema: string | null; table: string; from: string; column: ColumnDef }
  | { op: "drop_column"; db: string; schema: string | null; table: string; name: string };

export type DumpKind = "routines" | "triggers" | "events";

export interface DumpObjects {
  tables: string[];
  views: string[];
  routines: number;
  triggers: number;
  events: number;
}

export interface Preflight {
  objects: DumpObjects;
  unreadable: DumpKind[];
}

export type RowCount = { exact: number } | "uncountable";

export interface DumpSummary {
  tables: string[];
  views: string[];
  routines: number;
  triggers: number;
  events: number;
  rows: Record<string, RowCount>;
  databases: string[];
  collations: string[];
  definers: string[];
  sandbox_line: boolean;
  completed: boolean;
  missing_privileges: string[];
}

export interface PgDumpObjects {
  tables: string[];
  views: string[];
  sequences: string[];
}

export interface PgDumpTransaction {
  line: number;
  statement: string;
  large_objects: boolean;
}

export interface PgDumpSummary extends PgDumpObjects {
  rows: Record<string, number>;
  meta_commands: string[];
  refused_meta: string[];
  databases: string[];
  ambiguous_strings: number[];
  transactions: PgDumpTransaction[];
  completed: boolean;
}

export interface ExportReport<S = DumpSummary> {
  path: string;
  bytes: number;
  sha256: string;
  summary: S;
}

export type DumpStage = "backup" | "dump" | "download" | "fix" | "upload" | "import" | "check";

export interface DbProgress {
  id: string;
  stage: DumpStage;
  done: number;
  total: number | null;
}

export interface SnippetInput {
  name: string;
  command: string;
}

export interface Snippet extends SnippetInput {
  id: string;
  sort: number;
}

export interface LocalSessionInput {
  folder: string;
  name: string;
  command: string;
}

export interface LocalSession extends LocalSessionInput {
  id: string;
}

export interface ImportPreview {
  alias: string;
  host_name: string;
  user: string | null;
  port: number;
  identity_file: string | null;
  proxy_jump: string | null;
  exists: boolean;
  key_found: boolean;
}

export interface ImportOutcome {
  created: string[];
  skipped: string[];
  notes: string[];
}

export type Settings = Record<string, unknown>;

export interface McpBinary {
  path: string;
  exists: boolean;
}

export type SessionStatus = "connecting" | "connected" | "closed";

export type PromptKind = "password" | "passphrase" | "keyboard-interactive";

export interface StatusEvent {
  id: string;
  status: SessionStatus;
  reason: string | null;
}

export interface HostKeyRequest {
  id: string;
  host: string;
  port: number;
  key_type: string;
  fingerprint: string;
  kind: "unknown" | "mismatch";
  stored_fingerprint: string | null;
  jump: string | null;
  tunnel: string | null;
}

export interface PromptRequest {
  id: string;
  kind: PromptKind;
  prompt: string;
  jump: string | null;
  tunnel: string | null;
}

export type TabKind = "terminal" | "sftp" | "database" | "claude" | "local";

export type LiveEvent =
  | {
      t: "start";
      id: number;
      host_id: string;
      host: string;
      tool: string;
      detail: string;
      explanation: string | null;
      approval: boolean;
    }
  | { t: "output"; id: number; err: boolean; data: string }
  | { t: "end"; id: number; outcome: string; error: string | null; ms: number };

export interface Activity {
  conn: number;
  event: LiveEvent | null;
}

export type LiveAnswer = { t: "stop"; id: number } | { t: "approve"; id: number } | { t: "deny"; id: number; note: string | null };

export interface Tab {
  key: number;
  kind: TabKind;
  target: string;
  title: string;
  color: string | null;
  sessionId: string | null;
  error: string | null;
}

export interface Entry {
  name: string;
  path: string;
  is_dir: boolean;
  is_symlink: boolean;
  hidden: boolean;
  size: number;
  modified: number | null;
  permissions: number | null;
}

export interface PaneFs {
  list(path: string): Promise<Entry[]>;
  mkdir(path: string): Promise<void>;
  rename(from: string, to: string): Promise<void>;
  remove(path: string): Promise<void>;
  home(): Promise<string>;
  resolve(path: string): Promise<string>;
  roots(): Promise<string[]>;
}

export type Direction = "upload" | "download";

export type TransferState = "queued" | "running" | "done" | "failed" | "cancelled";

export interface Transfer {
  id: string;
  sftp_id: string;
  direction: Direction;
  local_path: string;
  remote_path: string;
  state: TransferState;
  reason?: string | null;
  bytes_done: number;
  bytes_total: number;
  current_file: string;
}
