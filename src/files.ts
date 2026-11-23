export const isWindows = navigator.userAgent.includes("Windows");

export function joinPath(dir: string, name: string, sep: string) {
  return dir.endsWith(sep) ? dir + name : dir + sep + name;
}

export function parentPath(path: string, sep: string) {
  const parts = path.split(sep).filter(Boolean);
  if (sep === "/") return parts.length ? `/${parts.slice(0, -1).join("/")}` : null;
  if (parts.length < 2) return null;
  return parts.length === 2 ? parts[0] + sep : parts.slice(0, -1).join(sep);
}

export function baseName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

const units = ["B", "KB", "MB", "GB", "TB"];

export function formatSize(bytes: number) {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  const digits = unit && value < 10 ? 1 : 0;
  return `${value.toFixed(digits)} ${units[unit]}`;
}

const dates = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function formatDate(seconds: number | null) {
  return seconds === null ? "" : dates.format(seconds * 1000);
}

const ages: [number, string][] = [
  [60, "min"],
  [24, "h"],
  [30, "d"],
  [12, "mo"],
];

export function formatAgo(iso: string | null) {
  if (!iso) return "never";
  let value = (Date.now() - Date.parse(iso)) / 60000;
  if (value < 1) return "just now";
  for (const [size, unit] of ages) {
    if (value < size) return `${Math.floor(value)} ${unit} ago`;
    value /= size;
  }
  return `${Math.floor(value)} y ago`;
}
