// A TypeScript V_share peer used by the interop test.
//   node peer.mjs receive <outDir>        listens on 127.0.0.1, prints "PORT <n>", then "RESULT <json>"
//   node peer.mjs send <port> <inDir>     sends every file in inDir, prints "RESULT <json>"
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dist = process.env.VSHARE_TS_DIST;
const { Receiver, Sender } = await import(pathToFileURL(join(dist, "index.js")).href);
const { connectToReceiver, listenForSenders } = await import(pathToFileURL(join(dist, "node.js")).href);

const [mode, a, b] = process.argv.slice(2);
const report = (value) => process.stdout.write(`RESULT ${JSON.stringify(value)}\n`);

if (mode === "receive") {
  const outDir = a;
  mkdirSync(outDir, { recursive: true });
  const server = await listenForSenders(
    0,
    (socket) => {
      new Receiver(socket, {
        device: { id: "ts-receiver-0001", name: "TS receiver", platform: "windows" },
        authorize: () => true,
        onOffer: async () => true,
        openSink: async (meta) => {
          const parts = [];
          return {
            write: async (data) => void parts.push(Buffer.from(data)),
            finish: async () => {
              writeFileSync(join(outDir, meta.name), Buffer.concat(parts));
              return meta.name;
            },
            abort: async () => {},
          };
        },
      })
        .start()
        .then((result) => {
          report(result);
          server.close();
          setTimeout(() => process.exit(0), 100);
        });
    },
    "127.0.0.1",
  );
  process.stdout.write(`PORT ${server.address().port}\n`);
} else if (mode === "send") {
  const dir = b;
  const files = readdirSync(dir).sort().map((name) => {
    const bytes = readFileSync(join(dir, name));
    return { name, size: bytes.length, mime: "application/octet-stream", read: async (o, l) => bytes.subarray(o, o + l) };
  });
  const socket = await connectToReceiver("127.0.0.1", Number(a));
  const result = await new Sender(socket, {
    device: { id: "ts-sender-00001", name: "TS sender", platform: "windows" },
    files,
  }).start();
  report(result);
  setTimeout(() => process.exit(0), 100);
}
