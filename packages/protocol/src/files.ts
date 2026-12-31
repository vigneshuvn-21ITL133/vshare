import { bytesToHex, sha256 } from "./crypto.js";

/**
 * A file the sender can read from. Implemented by the desktop (fs) and the mobile
 * app (expo-file-system), so the protocol never touches a file system directly.
 */
export interface FileSource {
  readonly name: string;
  readonly size: number;
  readonly mime: string;
  /** Returns exactly `length` bytes starting at `offset`. */
  read(offset: number, length: number): Promise<Uint8Array>;
}

/**
 * A file the receiver writes to. `finish()` makes the content final and returns a
 * human-readable location (a path or URI). `abort()` discards partial content.
 */
export interface FileSink {
  write(data: Uint8Array): Promise<void>;
  finish(): Promise<string>;
  abort(): Promise<void>;
  /**
   * Called instead of `abort()` when the connection is lost mid-file. `chunks` is how many whole
   * chunks, counted from the start, were written. A sink that can continue later keeps the partial
   * data and remembers `chunks`. Sinks without this method are aborted, as before.
   */
  suspend?(chunks: number): Promise<void>;
}

export function chunkCountFor(size: number, chunkSize: number): number {
  return Math.ceil(size / chunkSize);
}

/** Streams the whole source through SHA-256 without holding it in memory. */
export async function hashSource(source: FileSource, chunkSize: number): Promise<string> {
  const hasher = sha256.create();
  for (let offset = 0; offset < source.size; offset += chunkSize) {
    const length = Math.min(chunkSize, source.size - offset);
    const bytes = await source.read(offset, length);
    if (bytes.length !== length) {
      throw new Error(`short read while hashing ${source.name}`);
    }
    hasher.update(bytes);
  }
  return bytesToHex(hasher.digest());
}
