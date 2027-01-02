import { useEffect, useRef, useState } from "react";
import type { Snapshot } from "./shared";
import { formatNumber } from "./vshare";

export interface ThroughputSample {
  at: number;
  /** Bytes per second across all live transfers, averaged over a short window. */
  speed: number;
}

const WINDOW_MS = 60_000;

/**
 * Speed measured from real progress: the change in bytes done between snapshots, summed over the
 * live transfers. It keeps only the last minute, so memory stays bounded. With nothing
 * transferring it reports an empty list, never made-up data.
 */
export function useThroughput(snapshot: Snapshot): { samples: ThroughputSample[]; current: number; peak: number } {
  const previous = useRef<{ at: number; done: Map<string, number> } | null>(null);
  const [samples, setSamples] = useState<ThroughputSample[]>([]);

  useEffect(() => {
    const now = Date.now();
    const done = new Map<string, number>();
    for (const transfer of snapshot.transfers) done.set(transfer.id, transfer.bytesDone);

    const last = previous.current;
    previous.current = { at: now, done };
    if (done.size === 0) {
      setSamples((old) => (old.length === 0 ? old : []));
      return;
    }
    if (!last || now - last.at < 250) return;

    let delta = 0;
    for (const [id, bytes] of done) {
      const before = last.done.get(id);
      if (before !== undefined && bytes > before) delta += bytes - before;
    }
    const speed = delta / ((now - last.at) / 1000);
    setSamples((old) => {
      const kept = old.filter((sample) => now - sample.at <= WINDOW_MS);
      kept.push({ at: now, speed });
      return kept;
    });
  }, [snapshot]);

  const recent = samples.slice(-3);
  const current = recent.length ? recent.reduce((sum, s) => sum + s.speed, 0) / recent.length : 0;
  const peak = samples.reduce((max, s) => Math.max(max, s.speed), 0);
  return { samples, current, peak };
}

export function formatSpeed(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond < 1) return "0 B/s";
  const units = ["B/s", "KB/s", "MB/s", "GB/s"];
  const index = Math.min(Math.floor(Math.log(bytesPerSecond) / Math.log(1024)), units.length - 1);
  const value = bytesPerSecond / Math.pow(1024, index);
  return `${formatNumber(value, value >= 100 || index === 0 ? 0 : 1)} ${units[index]}`;
}
