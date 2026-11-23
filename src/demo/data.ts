import type {
  ColumnInfo,
  DatabaseInfo,
  DbConnection,
  Entry,
  ForwardRow,
  Group,
  Host,
  LiveEvent,
  RowsPage,
  Snippet,
  SshKey,
  Structure,
  TableInfo,
  Transfer,
} from "../types";

const now = Math.floor(Date.now() / 1000);
const ago = (minutes: number) => (minutes < 0 ? null : new Date(Date.now() - minutes * 60000).toISOString());
const red = "#d9534f";
const amber = "#e0a93b";
const green = "#8fb36a";

export const groups: Group[] = [
  { id: "g-lab", name: "Home lab", color: green },
  { id: "g-prod", name: "Production", color: red },
  { id: "g-stage", name: "Staging", color: amber },
];

const hostRows: [string, string, string, number, string, string | null, number, string | null][] = [
  ["backup", "198.51.100.7", "admin", 2200, "g-lab", green, 7 * 1440, null],
  ["bastion", "bastion.example.com", "admin", 2222, "g-prod", red, 26, null],
  ["cache-01", "cache-01.example.com", "deploy", 22, "g-prod", red, 2 * 1440, "h-bastion"],
  ["ci-runner", "ci.example.com", "deploy", 22, "g-stage", amber, 41, null],
  ["db-01", "db-01.example.com", "admin", 22, "g-prod", red, 26, "h-bastion"],
  ["media", "192.0.2.20", "admin", 22, "g-lab", green, -1, null],
  ["nas", "192.0.2.10", "admin", 22, "g-lab", green, 2 * 1440, null],
  ["pi-hole", "192.0.2.53", "admin", 22, "g-lab", green, 12 * 1440, null],
  ["staging-app", "203.0.113.24", "deploy", 22, "g-stage", amber, 1440, null],
  ["staging-db", "203.0.113.25", "admin", 22, "g-stage", amber, 5 * 1440, null],
  ["web-01", "web-01.example.com", "deploy", 22, "g-prod", red, 4, null],
  ["web-02", "web-02.example.com", "deploy", 22, "g-prod", red, 3 * 60, null],
];

export const hosts: Host[] = hostRows.map(([name, address, username, port, group, color, seen, jump]) => ({
  id: `h-${name}`,
  group_id: group,
  name,
  address,
  port,
  username,
  auth_kind: "key",
  key_id: username === "deploy" ? "k-deploy" : "k-admin",
  color,
  jump_host_id: jump,
  has_password: false,
  created_at: now - 90 * 86400,
  updated_at: now - 86400,
  last_connected_at: ago(seen),
}));

export const keys: SshKey[] = [
  {
    id: "k-admin",
    name: "admin",
    kind: "ed25519",
    public_key: "ssh-ed25519 AAAAexampleexampleexampleexampleexampleexample admin@example.com",
    fingerprint: "SHA256:example-admin-key-fingerprint",
    has_passphrase: true,
  },
  {
    id: "k-deploy",
    name: "deploy",
    kind: "ed25519",
    public_key: "ssh-ed25519 AAAAexampleexampleexampleexampleexampleexample deploy@example.com",
    fingerprint: "SHA256:example-deploy-key-fingerprint",
    has_passphrase: false,
  },
];

export const forwards: ForwardRow[] = [
  {
    id: "f-mysql",
    host_id: "h-db-01",
    name: "MySQL",
    bind_addr: "127.0.0.1",
    bind_port: 3307,
    target_host: "127.0.0.1",
    target_port: 3306,
    auto_start: true,
    sort: 0,
    state: "active",
    reason: null,
    connections: 1,
  },
];

export const snippets: Snippet[] = [
  { id: "s-disk", name: "Disk usage", command: "df -h", sort: 0 },
  { id: "s-nginx", name: "Tail nginx errors", command: "sudo tail -f /var/log/nginx/error.log", sort: 1 },
  { id: "s-queue", name: "Restart queue workers", command: "php artisan queue:restart", sort: 2 },
];

export const dbConnections: DbConnection[] = [
  {
    id: "c-analytics",
    name: "analytics",
    engine: "postgres",
    via: "direct",
    host_id: null,
    endpoint: "203.0.113.40:5432",
    username: "report",
    database: "analytics",
    color: amber,
    has_password: true,
    created_at: now - 30 * 86400,
    updated_at: now - 30 * 86400,
  },
  {
    id: "c-shop",
    name: "shop",
    engine: "mysql",
    via: "ssh",
    host_id: "h-db-01",
    endpoint: "127.0.0.1:3306",
    username: "shop",
    database: "shop",
    color: red,
    has_password: true,
    created_at: now - 60 * 86400,
    updated_at: now - 60 * 86400,
  },
];

const esc = "\x1b[";
const bold = (code: string, text: string) => `${esc}1;${code}m${text}${esc}0m`;
const color = (code: string, text: string) => `${esc}${code}m${text}${esc}0m`;
const prompt = (user: string, host: string, dir: string) =>
  `${bold("32", `${user}@${host}`)}:${bold("34", dir)}$ `;

function motd(address: string) {
  return [
    "Welcome to Ubuntu 24.04.3 LTS (GNU/Linux 6.8.0-87-generic x86_64)",
    "",
    "  System load:  0.12               Processes:             148",
    "  Usage of /:   41.6% of 77.35GB   Users logged in:       1",
    `  Memory usage: 38%                IPv4 address for eth0: ${address}`,
    "  Swap usage:   0%",
    "",
    "Last login: Mon Nov 23 09:12:44 2026 from 198.51.100.23",
  ];
}

const web = prompt("deploy", "web-01", "~");
const shop = prompt("deploy", "web-01", "/var/www/shop");

export const sessionOutput: Record<string, string[]> = {
  "h-web-01": [
    ...motd("203.0.113.10"),
    `${web}cd /var/www/shop && git log --oneline -5`,
    `${color("33", "a1f9c3e (")}${bold("36", "HEAD -> ")}${bold("32", "main")}${color("33", ", ")}${bold("31", "origin/main")}${color("33", ")")} Add CSV export for orders`,
    `${color("33", "7d2b8e1")} Fix VAT rounding on invoices`,
    `${color("33", "3c4e5f0")} Upgrade to PHP 8.4`,
    `${color("33", "e9a01b2")} Cache product images for 30 days`,
    `${color("33", "5b7d6a9")} Show stock level on the product page`,
    `${shop}systemctl status nginx --no-pager -n 0`,
    `${bold("32", "●")} nginx.service - A high performance web server and a reverse proxy server`,
    "     Loaded: loaded (/usr/lib/systemd/system/nginx.service; enabled; preset: enabled)",
    `     Active: ${bold("32", "active (running)")} since Fri 2026-11-20 06:31:02 UTC; 3 days ago`,
    "       Docs: man:nginx(8)",
    "   Main PID: 1184 (nginx)",
    "      Tasks: 5 (limit: 4557)",
    "     Memory: 9.8M (peak: 14.2M)",
    "        CPU: 1min 12.402s",
    "     CGroup: /system.slice/nginx.service",
    '             ├─1184 "nginx: master process /usr/sbin/nginx -g daemon on; master_process on;"',
    '             ├─1185 "nginx: worker process"',
    '             └─1186 "nginx: worker process"',
    `${shop}ls -lh storage/logs`,
    "total 18M",
    "-rw-rw-r-- 1 deploy www-data  12M Nov 23 09:41 laravel.log",
    "-rw-rw-r-- 1 deploy www-data 3.9M Nov 22 23:59 laravel-2026-11-22.log",
    "-rw-rw-r-- 1 deploy www-data 2.7M Nov 21 23:59 laravel-2026-11-21.log",
    `${shop}df -h /`,
    "Filesystem      Size  Used Avail Use% Mounted on",
    "/dev/sda1        78G   32G   46G  42% /",
    `${shop}php artisan queue:monitor default`,
    "",
    `  ${color("90", "Queue name")} ${color("90", "..........................................")} ${color("90", "Size / Status")}`,
    `  [redis] default ${color("90", "..................................................")} [3] ${bold("32", "OK")}`,
    "",
    shop,
  ],
  "h-db-01": [...motd("203.0.113.30"), prompt("admin", "db-01", "~")],
};

export function sessionText(hostId: string) {
  const host = hosts.find((item) => item.id === hostId);
  const lines = sessionOutput[hostId] ?? [...motd(host?.address ?? ""), prompt(host?.username ?? "admin", host?.name ?? "host", "~")];
  return lines.join("\r\n");
}

function entries(dir: string, rows: [string, number, number, string?][]): Entry[] {
  return rows.map(([name, size, minutes, flags = ""]) => ({
    name,
    path: dir === "/" ? `/${name}` : `${dir}/${name}`,
    is_dir: flags.includes("d"),
    is_symlink: flags.includes("l"),
    hidden: name.startsWith("."),
    size,
    modified: now - minutes * 60,
    permissions: flags.includes("d") ? 0o755 : 0o644,
  }));
}

export const localHome = "/Users/demo/Projects/shop";
export const remoteHome = "/home/deploy";

export const localFiles: Record<string, Entry[]> = {
  [localHome]: entries(localHome, [
    [".env.example", 1204, 9000],
    [".git", 0, 30, "d"],
    ["app", 0, 30, "d"],
    ["config", 0, 4200, "d"],
    ["database", 0, 2900, "d"],
    ["public", 0, 300, "d"],
    ["resources", 0, 75, "d"],
    ["routes", 0, 1500, "d"],
    ["storage", 0, 30, "d"],
    ["tests", 0, 75, "d"],
    ["artisan", 425, 40000],
    ["composer.json", 2311, 4200],
    ["composer.lock", 318744, 4200],
    ["package.json", 812, 9000],
    ["phpunit.xml", 1140, 40000],
    ["README.md", 3920, 1500],
    ["release-2026.11.tar.gz", 50961408, 12],
    ["vite.config.js", 402, 9000],
  ]),
};

export const remoteFiles: Record<string, Entry[]> = {
  [remoteHome]: entries(remoteHome, [
    [".bashrc", 3771, 90000],
    [".ssh", 0, 90000, "d"],
    ["backups", 0, 180, "d"],
    ["logs", 0, 2, "d"],
    ["releases", 0, 1500, "d"],
    ["shop", 0, 1500, "dl"],
    ["access.log.2026-11-22.gz", 27525120, 600],
    ["db-shop-2026-11-23.sql.gz", 886046720, 95],
    ["deploy.sh", 2148, 12000],
    ["release-2026.11.tar.gz", 50961408, 3],
    ["robots-staging.txt", 64, 40000],
  ]),
};

const mb = 1024 * 1024;

export function transfers(sftpId: string): Transfer[] {
  const base = { sftp_id: sftpId, reason: null };
  return [
    {
      ...base,
      id: "t-1",
      direction: "upload",
      local_path: `${localHome}/release-2026.11.tar.gz`,
      remote_path: `${remoteHome}/release-2026.11.tar.gz`,
      state: "done",
      bytes_done: 50961408,
      bytes_total: 50961408,
      current_file: `${localHome}/release-2026.11.tar.gz`,
    },
    {
      ...base,
      id: "t-2",
      direction: "download",
      local_path: `${localHome}/db-shop-2026-11-23.sql.gz`,
      remote_path: `${remoteHome}/db-shop-2026-11-23.sql.gz`,
      state: "running",
      bytes_done: 312 * mb,
      bytes_total: 886046720,
      current_file: `${remoteHome}/db-shop-2026-11-23.sql.gz`,
    },
    {
      ...base,
      id: "t-3",
      direction: "upload",
      local_path: `${localHome}/public`,
      remote_path: "/var/www/shop/public",
      state: "failed",
      reason: "Permission denied",
      bytes_done: 1835008,
      bytes_total: 9437184,
      current_file: "/var/www/shop/public/build/manifest.json",
    },
  ];
}

export const databases: DatabaseInfo[] = [
  { name: "analytics", system: false },
  { name: "shop", system: false },
  { name: "information_schema", system: true },
  { name: "mysql", system: true },
  { name: "performance_schema", system: true },
  { name: "sys", system: true },
];

const table = (name: string, rows: number | null, size: number | null, view = false): TableInfo => ({
  schema: null,
  name,
  view,
  rows_estimate: rows,
  engine: view ? null : "InnoDB",
  collation: view ? null : "utf8mb4_0900_ai_ci",
  size_bytes: size,
});

export const tables: Record<string, TableInfo[]> = {
  shop: [
    table("categories", 24, 16384),
    table("order_items", 61507, 6832128),
    table("orders", 18342, 3686400),
    table("payments", 18104, 2637824),
    table("products", 1286, 1589248),
    table("reviews", 4913, 1097728),
    table("users", 9876, 2179072),
    table("daily_revenue", null, null, true),
  ],
  analytics: [table("events", 2840112, 412090368), table("sessions", 391204, 50380800)],
};

const column = (name: string, type: string, nullable = false, extra = ""): ColumnInfo => ({
  name,
  column_type: type,
  data_type: type.replace(/\(.*$/, "").split(" ")[0],
  nullable,
  default: null,
  extra,
  comment: "",
  collation: type.startsWith("varchar") || type.startsWith("char") ? "utf8mb4_0900_ai_ci" : null,
  generated: false,
});

export const ordersStructure: Structure = {
  columns: [
    column("id", "bigint unsigned", false, "auto_increment"),
    column("user_id", "bigint unsigned"),
    column("status", "varchar(16)"),
    column("total", "decimal(10,2)"),
    column("created_at", "datetime"),
  ],
  indexes: [
    { name: "PRIMARY", unique: true, columns: ["id"] },
    { name: "orders_user_id_index", unique: false, columns: ["user_id"] },
  ],
  key: ["id"],
  foreign_keys: [
    {
      name: "orders_user_id_foreign",
      columns: ["user_id"],
      ref_db: "shop",
      ref_schema: null,
      ref_table: "users",
      ref_columns: ["id"],
    },
  ],
};

const people = [
  "Maya Chen",
  "Tomás Rivera",
  "Priya Natarajan",
  "Jonas Weber",
  "Aiko Tanaka",
  "Lena Kowalski",
  "Omar Haddad",
  "Sofia Rossi",
  "Daniel Okafor",
  "Hannah Berg",
  "Lucas Martin",
  "Emma Lindqvist",
  "Noah Fischer",
  "Zara Ahmed",
  "Felix Novak",
  "Chloe Dubois",
];
const statuses = ["paid", "delivered", "shipped", "pending", "delivered", "shipped", "refunded", "paid", "delivered", "cancelled"];
const pad = (n: number) => String(n).padStart(2, "0");
const stamp = (date: Date) =>
  `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())} ${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}:${pad(date.getUTCSeconds())}`;
const text = (value: string) => ({ kind: "text" as const, text: value, truncated: false });

export function ordersPage(perPage: number): RowsPage {
  const start = Date.UTC(2026, 10, 23, 9, 41, 7);
  const rows = Array.from({ length: perPage }, (_, i) => {
    const status = statuses[(i * 3 + 1) % statuses.length];
    const created = new Date(start - (i * 17 + ((i * 7) % 11)) * 60000 - ((i * 13) % 60) * 1000);
    return [
      text(String(18342 - i)),
      text(String(1001 + ((i * 7 + 3) % people.length))),
      text(status),
      text((((i * 3739) % 24000) / 100 + 9.9).toFixed(2)),
      text(stamp(created)),
    ];
  });
  return {
    columns: ordersStructure.columns.map((item) => item.name),
    rows,
    total: 18342,
    estimated: false,
    labels: { user_id: Object.fromEntries(people.map((name, i) => [String(1001 + i), name])) },
  };
}

export const claudeEvents: LiveEvent[] = [
  {
    t: "start",
    id: 1,
    host_id: "h-web-01",
    host: "web-01",
    tool: "run_command",
    detail: "tail -n 2 /var/log/nginx/error.log",
    explanation: "Checkout returns 502 since this morning. Reading the latest nginx errors.",
    approval: true,
  },
  {
    t: "output",
    id: 1,
    err: false,
    data:
      "2026/11/23 09:40:55 [error] 1185#1185: *48207 upstream timed out (110: Connection timed out) while reading response header from upstream\n" +
      "2026/11/23 09:41:07 [error] 1186#1186: *48211 upstream timed out (110: Connection timed out) while reading response header from upstream\n",
  },
  { t: "end", id: 1, outcome: "exit 0", error: null, ms: 412 },
  {
    t: "start",
    id: 2,
    host_id: "h-web-01",
    host: "web-01",
    tool: "run_command",
    detail: "sudo tail -n 3 /var/log/php8.4-fpm.log",
    explanation: "nginx gives up waiting for PHP-FPM. Checking whether the worker pool is full.",
    approval: true,
  },
  {
    t: "output",
    id: 2,
    err: false,
    data:
      "[23-Nov-2026 09:38:12] WARNING: [pool www] server reached pm.max_children setting (10), consider raising it\n" +
      "[23-Nov-2026 09:40:51] WARNING: [pool www] server reached pm.max_children setting (10), consider raising it\n" +
      "[23-Nov-2026 09:41:03] WARNING: [pool www] seems busy (you may need to increase pm.start_servers, or pm.min/max_spare_servers), spawning 8 children\n",
  },
  { t: "end", id: 2, outcome: "exit 0", error: null, ms: 538 },
  {
    t: "start",
    id: 5,
    host_id: "h-web-01",
    host: "web-01",
    tool: "read_file",
    detail: "/etc/php/8.4/fpm/pool.d/www.conf",
    explanation: null,
    approval: false,
  },
  { t: "end", id: 5, outcome: "ok", error: null, ms: 184 },
  {
    t: "start",
    id: 3,
    host_id: "h-web-01",
    host: "web-01",
    tool: "run_command",
    detail: "free -m | head -2",
    explanation: "Checking free memory before raising the worker limit.",
    approval: true,
  },
  {
    t: "output",
    id: 3,
    err: false,
    data:
      "               total        used        free      shared  buff/cache   available\n" +
      "Mem:            7941        3874         402         212        3998        4067\n",
  },
  { t: "end", id: 3, outcome: "exit 0", error: null, ms: 297 },
  {
    t: "start",
    id: 4,
    host_id: "h-web-01",
    host: "web-01",
    tool: "run_command",
    detail: "sudo sed -i 's/^pm.max_children = 10$/pm.max_children = 24/' /etc/php/8.4/fpm/pool.d/www.conf",
    explanation:
      "The pool hits pm.max_children (10) at peak times. Raise it to 24, which fits in the 4 GB still available, then reload.",
    approval: true,
  },
];
