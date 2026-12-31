import { describe, expect, it } from "vitest";
import {
  Connection,
  PROTOCOL_VERSION,
  Receiver,
  Sender,
  deriveSession,
  generateKeypair,
  randomHex,
  sha256,
  type ByteSocket,
  type DeviceInfo,
  type FileMeta,
  type FileSink,
  type Offer,
  type ReceiveResult,
  type ReceiverOptions,
  type ResumePlan,
  type SendResult,
} from "../src/index.js";
import { bytesEqual, memorySource, randomBytesOf } from "./helpers.js";

const senderDevice: DeviceInfo = { id: "sender-device-0001", name: "Laptop", platform: "windows" };
const otherDevice: DeviceInfo = { id: "someone-else-0002", name: "Intruder", platform: "windows" };
const receiverDevice: DeviceInfo = { id: "receiver-device-01", name: "Phone", platform: "android" };
const CHUNK = 64 * 1024;

/** In-memory connection that can be cut like a dropped Wi-Fi link. */
function socketPair() {
  let dead = false;
  const handlers = { aData: undefined as ((d: Uint8Array) => void) | undefined, bData: undefined as ((d: Uint8Array) => void) | undefined, aClose: undefined as ((e?: Error) => void) | undefined, bClose: undefined as ((e?: Error) => void) | undefined };
  const make = (own: "a" | "b"): ByteSocket => {
    const peer = own === "a" ? "b" : "a";
    return {
      write: (data) => {
        if (dead) return;
        const copy = data.slice();
        setImmediate(() => (handlers[`${peer}Data` as "aData"] ?? (() => undefined))(copy));
      },
      close: () => {
        if (dead) return;
        setImmediate(() => {
          dead = true;
          handlers.aClose?.();
          handlers.bClose?.();
        });
      },
      onData: (h) => (handlers[`${own}Data` as "aData"] = h),
      onClose: (h) => (handlers[`${own}Close` as "aClose"] = h),
    };
  };
  return {
    sender: make("a"),
    receiver: make("b"),
    cut: () => {
      dead = true;
      setImmediate(() => {
        handlers.aClose?.(new Error("connection reset"));
        handlers.bClose?.(new Error("connection reset"));
      });
    },
  };
}

interface Kept {
  transferId: string;
  senderId: string;
  metas: Map<string, FileMeta>;
  /** One entry per whole chunk of each unfinished file. */
  partial: Map<string, Uint8Array[]>;
  done: Map<string, { meta: FileMeta; location: string }>;
}

/** A receiver-side store that keeps partial files, the way a real app would on disk. */
class KeepStore {
  kept?: Kept;
  files = new Map<string, Uint8Array>();
  aborted: string[] = [];
  resumeCalls = 0;
  /** What `resume` returned in the latest call, for assertions. */
  lastPlans = new Map<string, ResumePlan>();

  sink(meta: FileMeta, transferId: string, senderId: string, initial: Uint8Array[] = []): FileSink {
    const parts = initial.slice();
    const store = this;
    const remember = (chunks: number) => {
      if (!store.kept || store.kept.transferId !== transferId) {
        store.kept = { transferId, senderId, metas: new Map(), partial: new Map(), done: new Map() };
      }
      store.kept.metas.set(meta.id, meta);
      store.kept.partial.set(meta.id, parts.slice(0, chunks));
    };
    return {
      write: async (data) => void parts.push(data.slice()),
      finish: async () => {
        const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
        let at = 0;
        for (const part of parts) (out.set(part, at), (at += part.length));
        store.files.set(meta.name, out);
        remember(0);
        store.kept!.partial.delete(meta.id);
        store.kept!.done.set(meta.id, { meta, location: `mem://${meta.name}` });
        return `mem://${meta.name}`;
      },
      abort: async () => {
        store.aborted.push(meta.name);
        store.kept?.partial.delete(meta.id);
      },
      suspend: async (chunks) => remember(chunks),
    };
  }

  options(senderId = senderDevice.id): Pick<ReceiverOptions, "openSink" | "resume"> {
    return {
      openSink: async (meta, transferId) => this.sink(meta, transferId, senderId),
      resume: async (offer: Offer, { sender }) => {
        this.resumeCalls += 1;
        const plans = new Map<string, ResumePlan>();
        const kept = this.kept;
        // Only data from the same transfer and the same device is trusted. Single use.
        if (!kept || kept.transferId !== offer.transferId || kept.senderId !== sender.id) return plans;
        this.kept = undefined;
        for (const meta of offer.files) {
          const done = kept.done.get(meta.id);
          const same = (a: FileMeta, b: FileMeta) =>
            a.name === b.name && a.size === b.size && a.sha256 === b.sha256 && a.chunkSize === b.chunkSize;
          if (done && same(done.meta, meta)) {
            plans.set(meta.id, { done: true, location: done.location });
            continue;
          }
          const parts = kept.partial.get(meta.id);
          const old = kept.metas.get(meta.id);
          if (!parts || !old || !same(old, meta)) continue;
          const prefixHash = sha256.create();
          parts.forEach((part) => prefixHash.update(part));
          plans.set(meta.id, { done: false, chunks: parts.length, sink: this.sink(meta, offer.transferId, sender.id, parts), prefixHash });
        }
        this.lastPlans = plans;
        return plans;
      },
    };
  }
}

interface Attempt {
  send: SendResult;
  recv: ReceiveResult;
  /** Chunks the receiver processed in this attempt. */
  chunksReceived: number;
  transferId: string;
}

async function attempt(
  store: KeepStore,
  files: ReturnType<typeof memorySource>[],
  opts: {
    resumeTransferId?: string;
    cutAfterChunks?: number;
    device?: DeviceInfo;
    receiverOptions?: Partial<ReceiverOptions>;
    onReceiver?: (receiver: Receiver) => void;
  } = {},
): Promise<Attempt> {
  const pair = socketPair();
  let chunksReceived = 0;
  const receiver = new Receiver(pair.receiver, {
    device: receiverDevice,
    authorize: () => true,
    onOffer: async () => true,
    ...store.options(opts.device?.id ?? senderDevice.id),
    onProgress: () => {
      chunksReceived += 1;
      if (opts.cutAfterChunks !== undefined && chunksReceived === opts.cutAfterChunks) pair.cut();
    },
    ...opts.receiverOptions,
  });
  opts.onReceiver?.(receiver);
  const sender = new Sender(pair.sender, {
    device: opts.device ?? senderDevice,
    files,
    chunkSize: CHUNK,
    resumeTransferId: opts.resumeTransferId,
  });
  const recvPromise = receiver.start();
  const sendPromise = sender.start();
  const [send, recv] = await Promise.all([sendPromise, recvPromise]);
  return { send, recv, chunksReceived, transferId: sender.transferId };
}

const big = randomBytesOf(CHUNK * 40 + 123, 11);
const chunksOfBig = 41;

describe("resuming an interrupted transfer", () => {
  it("continues from the stored chunks after the connection drops, and the file is identical", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    expect(first.send.state).toBe("interrupted");
    expect(first.recv.state).toBe("interrupted");
    const transferId = (first.send as { transferId: string }).transferId;
    expect((first.recv as { transferId: string }).transferId).toBe(transferId);
    const kept = store.kept!.partial.get("f0")!;
    expect(kept.length).toBeGreaterThanOrEqual(15);
    expect(kept.length).toBeLessThan(chunksOfBig);
    expect(store.files.has("big.bin")).toBe(false);

    const second = await attempt(store, [memorySource("big.bin", big)], { resumeTransferId: transferId });
    expect(second.send.state).toBe("done");
    expect(second.recv.state).toBe("done");
    // Only the missing chunks travelled again.
    expect(second.chunksReceived).toBe(chunksOfBig - kept.length);
    expect(bytesEqual(store.files.get("big.bin"), big)).toBe(true);
  });

  it("skips files that were finished earlier and resumes the one that was cut", async () => {
    const store = new KeepStore();
    const a = randomBytesOf(CHUNK * 3, 1);
    const b = randomBytesOf(CHUNK * 20 + 5, 2);
    const files = () => [memorySource("a.bin", a), memorySource("b.bin", b)];
    // a.bin is 3 chunks, so cutting at chunk 10 lands inside b.bin.
    const first = await attempt(store, files(), { cutAfterChunks: 10 });
    expect(first.send.state).toBe("interrupted");
    expect(store.files.has("a.bin")).toBe(true);
    const keptB = store.kept!.partial.get("f1")!.length;

    const second = await attempt(store, files(), { resumeTransferId: (first.send as { transferId: string }).transferId });
    expect(second.send.state).toBe("done");
    expect(second.chunksReceived).toBe(21 - keptB);
    expect(second.recv.state === "done" && second.recv.files.length).toBe(2);
    expect(bytesEqual(store.files.get("a.bin"), a)).toBe(true);
    expect(bytesEqual(store.files.get("b.bin"), b)).toBe(true);
  });

  it("restarts from zero when the source file changed, and never mixes old and new data", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const changed = big.slice();
    changed[CHUNK * 3] ^= 0xff; // one byte inside data that was already stored
    const second = await attempt(store, [memorySource("big.bin", changed)], {
      resumeTransferId: (first.send as { transferId: string }).transferId,
    });
    expect(second.send.state).toBe("done");
    expect(second.chunksReceived).toBe(chunksOfBig); // nothing reused
    expect(bytesEqual(store.files.get("big.bin"), changed)).toBe(true);
  });

  it("falls back to a full transfer when the receiver does not support resume", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const second = await attempt(store, [memorySource("big.bin", big)], {
      resumeTransferId: (first.send as { transferId: string }).transferId,
      receiverOptions: { resume: undefined },
    });
    expect(second.send.state).toBe("done");
    expect(second.chunksReceived).toBe(chunksOfBig);
    expect(bytesEqual(store.files.get("big.bin"), big)).toBe(true);
  });

  it("does not trust stored data offered by a different device", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const second = await attempt(store, [memorySource("big.bin", big)], {
      resumeTransferId: (first.send as { transferId: string }).transferId,
      device: otherDevice,
    });
    expect(second.send.state).toBe("done");
    expect(second.chunksReceived).toBe(chunksOfBig);
  });

  it("a second attempt cannot reuse stored data that a first attempt already took", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const id = (first.send as { transferId: string }).transferId;
    const second = await attempt(store, [memorySource("big.bin", big)], { resumeTransferId: id, cutAfterChunks: 5 });
    expect(second.send.state).toBe("interrupted");
    // The store handed the partial file to the second attempt only. A third, simultaneous claim gets nothing.
    store.kept = undefined;
    const third = await attempt(store, [memorySource("big.bin", big)], { resumeTransferId: id });
    expect(third.send.state).toBe("done");
    expect(third.chunksReceived).toBe(chunksOfBig);
  });

  it("detects tampered stored data by the final hash, discards it, and the next try succeeds", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const id = (first.send as { transferId: string }).transferId;
    store.kept!.partial.get("f0")![2][7] ^= 1; // flip a bit on "disk"

    const second = await attempt(store, [memorySource("big.bin", big)], { resumeTransferId: id });
    expect(second.send.state).toBe("error");
    expect(second.recv.state).toBe("error");
    expect(store.files.has("big.bin")).toBe(false);
    expect(store.aborted).toContain("big.bin");
    expect(store.kept?.partial.get("f0")).toBeUndefined();

    const third = await attempt(store, [memorySource("big.bin", big)], { resumeTransferId: id });
    expect(third.send.state).toBe("done");
    expect(third.chunksReceived).toBe(chunksOfBig);
    expect(bytesEqual(store.files.get("big.bin"), big)).toBe(true);
  });

  it("cancelling a resumed transfer discards the partial file", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const id = (first.send as { transferId: string }).transferId;
    let receiverRef: Receiver | undefined;
    let seen = 0;
    const second = await attempt(store, [memorySource("big.bin", big)], {
      resumeTransferId: id,
      onReceiver: (receiver) => (receiverRef = receiver),
      receiverOptions: {
        onProgress: () => {
          seen += 1;
          if (seen === 3) receiverRef!.cancel(); // cancel while the resumed file is open
        },
      },
    });
    expect(seen).toBeGreaterThanOrEqual(3);
    expect(second.recv.state).toBe("cancelled");
    expect(store.files.has("big.bin")).toBe(false);
    expect(store.kept?.partial.get("f0")).toBeUndefined();
  });

  it("asks the user first: a declined resume offer touches no stored data", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const before = store.resumeCalls;
    let offered: Offer | undefined;
    const second = await attempt(store, [memorySource("big.bin", big)], {
      resumeTransferId: (first.send as { transferId: string }).transferId,
      receiverOptions: {
        onOffer: async (offer) => {
          offered = offer;
          return false;
        },
      },
    });
    expect(offered?.resume).toBe(true);
    expect(second.send.state).toBe("declined");
    expect(store.resumeCalls).toBe(before);
    expect(store.kept?.partial.get("f0")?.length).toBeGreaterThan(0); // still there for a later retry
  });

  it("uses fresh session keys for every attempt", async () => {
    const seen: string[] = [];
    for (let i = 0; i < 2; i++) {
      const store = new KeepStore();
      const pair = socketPair();
      const receiver = new Receiver(pair.receiver, {
        device: receiverDevice,
        authorize: () => true,
        onOffer: async () => true,
        ...store.options(),
        onState: (state, detail) => {
          if (state === "verifying" && detail?.verificationCode) seen.push(detail.verificationCode);
        },
      });
      const sender = new Sender(pair.sender, { device: senderDevice, files: [memorySource("x", randomBytesOf(10))], resumeTransferId: "fixed-transfer-id" });
      await Promise.all([receiver.start(), sender.start()]);
    }
    // Same transfer id, different keys: the verification codes (derived from the keys) differ.
    expect(seen[0]).not.toBe(seen[1]);
  });
});

describe("a receiver that sends bad resume data", () => {
  /** A bare receiver that completes the handshake, then answers the OFFER with the given ACCEPT body. */
  async function runAgainstFake(resume: unknown): Promise<SendResult> {
    const pair = socketPair();
    const connection = new Connection(pair.receiver);
    const keypair = generateKeypair();
    const nonce = randomHex(16);
    connection.onMessage((message) => {
      if (message.type === "HELLO") {
        connection.sendControl({
          type: "HELLO",
          version: PROTOCOL_VERSION,
          device: receiverDevice,
          pubKey: keypair.publicKeyHex,
          nonce,
        });
        deriveSession(keypair, message.pubKey, nonce, message.nonce);
      } else if (message.type === "OFFER") {
        connection.sendControl({ type: "ACCEPT", transferId: message.transferId, resume } as never);
      }
    });
    const sender = new Sender(pair.sender, {
      device: senderDevice,
      files: [memorySource("f.bin", randomBytesOf(CHUNK * 4))],
      chunkSize: CHUNK,
      resumeTransferId: "interrupted-transfer-id",
    });
    return sender.start();
  }

  it.each([
    ["more chunks than the file has", [{ fileId: "f0", chunks: 99, done: false }]],
    ["a file that is not in the offer", [{ fileId: "zz", chunks: 1, done: false }]],
    ["the same file twice", [{ fileId: "f0", chunks: 1, done: false }, { fileId: "f0", chunks: 2, done: false }]],
    ["done with a wrong chunk count", [{ fileId: "f0", chunks: 2, done: true }]],
  ])("the sender refuses %s", async (_name, resume) => {
    const result = await runAgainstFake(resume);
    expect(result.state).toBe("error");
    expect(result.state === "error" && result.error).toMatch(/resume data/);
  });

  it("the sender refuses resume data for a transfer that was not a resume", async () => {
    const pair = socketPair();
    const connection = new Connection(pair.receiver);
    const keypair = generateKeypair();
    connection.onMessage((message) => {
      if (message.type === "HELLO") {
        connection.sendControl({ type: "HELLO", version: PROTOCOL_VERSION, device: receiverDevice, pubKey: keypair.publicKeyHex, nonce: randomHex(16) });
      } else if (message.type === "OFFER") {
        expect(message.resume).toBeUndefined();
        connection.sendControl({ type: "ACCEPT", transferId: message.transferId, resume: [{ fileId: "f0", chunks: 1, done: false }] });
      }
    });
    const result = await new Sender(pair.sender, { device: senderDevice, files: [memorySource("f.bin", randomBytesOf(CHUNK * 2))], chunkSize: CHUNK }).start();
    expect(result.state).toBe("error");
  });
});

describe("the protocol receiver validates what the app hands back", () => {
  it("discards resume data that does not fit the offer instead of trusting it", async () => {
    const store = new KeepStore();
    const first = await attempt(store, [memorySource("big.bin", big)], { cutAfterChunks: 15 });
    const id = (first.send as { transferId: string }).transferId;
    const aborted: string[] = [];
    const bogus = (name: string): FileSink => ({
      write: async () => undefined,
      finish: async () => "x",
      abort: async () => void aborted.push(name),
    });
    const second = await attempt(store, [memorySource("big.bin", big)], {
      resumeTransferId: id,
      receiverOptions: {
        resume: async () =>
          new Map<string, ResumePlan>([
            ["f0", { done: false, chunks: 9999, sink: bogus("too-long"), prefixHash: sha256.create() }],
            ["nope", { done: false, chunks: 1, sink: bogus("unknown-file"), prefixHash: sha256.create() }],
          ]),
        openSink: store.options().openSink,
      },
    });
    expect(second.send.state).toBe("done");
    expect(second.chunksReceived).toBe(chunksOfBig);
    expect(aborted.sort()).toEqual(["too-long", "unknown-file"]);
  });

  it("finishes at once when every file was already received", async () => {
    const store = new KeepStore();
    const small = randomBytesOf(CHUNK * 2, 5);
    const first = await attempt(store, [memorySource("s.bin", small)]);
    expect(first.send.state).toBe("done");
    const again = await attempt(store, [memorySource("s.bin", small)], { resumeTransferId: first.transferId });
    expect(again.send.state).toBe("done");
    expect(again.recv.state).toBe("done");
    expect(again.chunksReceived).toBe(0);
  });
});
