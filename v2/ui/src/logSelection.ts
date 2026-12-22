import type { LogFileEntry } from "./api";

// Use current list metadata on every refresh so the reader reloads a growing file.
export function refreshedLog(files: LogFileEntry[], current: LogFileEntry | null) {
  return files.find(file => file.path === current?.path) ?? files[0] ?? null;
}

export function afterLogDelete(current: LogFileEntry | null, deletedPath: string) {
  return current?.path === deletedPath ? null : current;
}
