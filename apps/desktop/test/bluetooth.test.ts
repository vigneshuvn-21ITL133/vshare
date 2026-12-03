import { describe, expect, it } from "vitest";
import { BluetoothBridge, type BridgeTransport } from "../electron/bluetooth.js";

/** A stand-in for the bridge process: records what is sent and lets the test send lines back. */
function fakeBridge() {
  const sent: Array<Record<string, unknown>> = [];
  let lineHandler: (line: string) => void = () => undefined;
  let exitHandler: (reason: string) => void = () => undefined;
  const transport: BridgeTransport = {
    send(line) {
      sent.push(JSON.parse(line) as Record<string, unknown>);
    },
    onLine(handler) {
      lineHandler = handler;
    },
    onExit(handler) {
      exitHandler = handler;
    },
    stop() {},
  };
  return {
    transport,
    sent,
    last: () => sent[sent.length - 1],
    reply: (message: object) => lineHandler(JSON.stringify(message)),
    event: (message: object) => lineHandler(JSON.stringify(message)),
    rawLine: (line: string) => lineHandler(line),
    exit: (reason: string) => exitHandler(reason),
  };
}

const base64Of = (text: string) => Buffer.from(text, "utf8").toString("base64");

describe("BluetoothBridge", () => {
  it("lists paired devices from the reply", async () => {
    const fake = fakeBridge();
    const bridge = new BluetoothBridge(() => fake.transport);
    const pending = bridge.paired();
    expect(fake.last().cmd).toBe("paired");
    fake.reply({ id: fake.last().id, ok: true, data: { devices: [{ name: "Pixel", address: "AA:BB:CC:DD:EE:FF" }] } });
    await expect(pending).resolves.toEqual([{ name: "Pixel", address: "AA:BB:CC:DD:EE:FF" }]);
  });

  it("rejects when the bridge reports an error", async () => {
    const fake = fakeBridge();
    const bridge = new BluetoothBridge(() => fake.transport);
    const pending = bridge.connect("AA:BB:CC:DD:EE:FF");
    fake.reply({ id: fake.last().id, ok: false, error: "The phone is not offering V_share." });
    await expect(pending).rejects.toThrow("not offering V_share");
  });

  it("sends raw bytes as base64 and passes received bytes through in whatever pieces they arrive", async () => {
    const fake = fakeBridge();
    const bridge = new BluetoothBridge(() => fake.transport);
    const connecting = bridge.connect("AA:BB:CC:DD:EE:FF");
    fake.reply({ id: fake.last().id, ok: true });
    const socket = await connecting;

    const received: Uint8Array[] = [];
    socket.onData((piece) => received.push(piece));

    const outgoing = new Uint8Array([1, 2, 3, 250]);
    socket.write(outgoing);
    expect(fake.last()).toEqual({ cmd: "write", data: Buffer.from(outgoing).toString("base64") });

    // One burst arrives in two reads. The socket passes the bytes on as they come.
    fake.event({ event: "data", data: Buffer.from([9, 8]).toString("base64") });
    fake.event({ event: "data", data: Buffer.from([7]).toString("base64") });
    expect(Buffer.concat(received.map((piece) => Buffer.from(piece)))).toEqual(Buffer.from([9, 8, 7]));
  });

  it("does not treat a line break in the data as a boundary", async () => {
    const fake = fakeBridge();
    const bridge = new BluetoothBridge(() => fake.transport);
    const connecting = bridge.connect("AA:BB:CC:DD:EE:FF");
    fake.reply({ id: fake.last().id, ok: true });
    const socket = await connecting;
    const received: Uint8Array[] = [];
    socket.onData((piece) => received.push(piece));

    const bytes = new Uint8Array([1, 10, 2, 10]);
    fake.event({ event: "data", data: Buffer.from(bytes).toString("base64") });
    expect(received.map((piece) => Buffer.from(piece))).toEqual([Buffer.from(bytes)]);
  });

  it("hands an incoming phone to the listener and closes cleanly", async () => {
    const fake = fakeBridge();
    const bridge = new BluetoothBridge(() => fake.transport);
    const peers: Array<{ name: string; address: string }> = [];
    let incomingSocket: { onClose(handler: (error?: Error) => void): void; onData(handler: (data: Uint8Array) => void): void } | null = null;

    const listening = bridge.listen((socket, peer) => {
      incomingSocket = socket;
      peers.push(peer);
    });
    fake.reply({ id: fake.last().id, ok: true });
    await listening;

    fake.event({ event: "connected", name: "Pixel", address: "11:22:33:44:55:66" });
    expect(peers).toEqual([{ name: "Pixel", address: "11:22:33:44:55:66" }]);
    expect(incomingSocket).not.toBeNull();

    let closeArgs: unknown[] | null = null;
    incomingSocket!.onClose((error) => {
      closeArgs = [error];
    });
    fake.event({ event: "closed", reason: "end" });
    expect(closeArgs).toEqual([undefined]);
  });

  it("ignores lines that are not JSON", async () => {
    const fake = fakeBridge();
    const bridge = new BluetoothBridge(() => fake.transport);
    const pending = bridge.paired();
    fake.rawLine("Build succeeded.");
    fake.reply({ id: fake.last().id, ok: true, data: { devices: [] } });
    await expect(pending).resolves.toEqual([]);
  });

  it("rejects pending requests and reports the failure when the bridge exits", async () => {
    const fake = fakeBridge();
    const failures: string[] = [];
    const bridge = new BluetoothBridge(() => fake.transport, (message) => failures.push(message));
    const pending = bridge.paired();
    fake.exit("The Bluetooth bridge stopped (exit code 1).");
    await expect(pending).rejects.toThrow("exit code 1");
    expect(failures).toEqual(["The Bluetooth bridge stopped (exit code 1)."]);
  });
});
