// Types and channel names shared by the Electron main process, preload script, and renderer.
// Nothing in this file may import Node or Electron modules.

export type ThemeMode = "system" | "light" | "dark";

import type { Language } from "./languages";
export type { Language };

export interface Settings {
  deviceId: string;
  deviceName: string;
  port: number;
  downloadDir: string;
  theme: ThemeMode;
  language: Language;
  /** Accept senders that connect by IP:port without scanning the QR code. */
  allowManualConnections: boolean;
}

export type TransferState =
  | "preparing"
  | "connecting"
  | "verifying"
  | "waiting"
  | "sending"
  | "receiving"
  | "paused"
  | "done"
  | "declined"
  | "cancelled"
  | "error";

export interface TransferView {
  id: string;
  direction: "send" | "receive";
  peer: string;
  fileNames: string[];
  fileCount: number;
  totalBytes: number;
  bytesDone: number;
  currentFile: string | null;
  state: TransferState;
  paused: boolean;
  verificationCode: string | null;
  error: string | null;
  startedAt: number;
}

export type HistoryStatus = "done" | "declined" | "cancelled" | "error";

export interface HistoryEntry {
  id: string;
  direction: "send" | "receive";
  name: string;
  size: number;
  peer: string;
  status: HistoryStatus;
  when: number;
  location: string | null;
}

export interface PendingOffer {
  id: string;
  peer: string;
  fileNames: string[];
  fileCount: number;
  totalBytes: number;
  verificationCode: string;
  expiresAt: number;
}

export interface ListenInfo {
  listening: boolean;
  host: string | null;
  port: number;
  pairUri: string | null;
  pairExpiresAt: number | null;
  qrDataUrl: string | null;
  error: string | null;
}

/** A device paired with this PC in Windows. `address` is the Bluetooth address, for example AA:BB:CC:DD:EE:FF. */
export interface BluetoothDeviceInfo {
  name: string;
  address: string;
}

export type BluetoothPairedResult = { ok: true; devices: BluetoothDeviceInfo[] } | { ok: false; error: string };

export interface BluetoothInfo {
  /** False when the app was started without the Bluetooth bridge. */
  available: boolean;
  /** True while this PC accepts phones over Bluetooth. */
  accepting: boolean;
  error: string | null;
}

/** An outgoing transfer that lost its connection and can continue where it stopped. */
export interface ResumableView {
  id: string;
  peer: string;
  fileNames: string[];
  fileCount: number;
  totalBytes: number;
  interruptedAt: number;
}

export interface Snapshot {
  settings: Settings;
  listen: ListenInfo;
  localAddresses: string[];
  transfers: TransferView[];
  history: HistoryEntry[];
  offers: PendingOffer[];
  bluetooth: BluetoothInfo;
  /** Not sent by the Electron app. */
  resumable?: ResumableView[];
}

/** `name` is the path the receiver sees. For folder contents it includes the folder: "Trip/day1/a.txt". */
export interface PickedFile {
  path: string;
  name: string;
  size: number;
}

export type SendOutcome = { ok: true } | { ok: false; error: string };

export type TransferAction = "pause" | "resume" | "cancel";

export interface VShareApi {
  getSnapshot(): Promise<Snapshot>;
  onSnapshot(callback: (snapshot: Snapshot) => void): () => void;
  pickFiles(): Promise<PickedFile[]>;
  pickFolder(): Promise<PickedFile[]>;
  statFiles(paths: string[]): Promise<PickedFile[]>;
  /** Desktop: called with the real paths of files dropped on the window. Returns an unsubscribe function. */
  onFilesDropped(callback: (paths: string[]) => void, onHover?: (over: boolean) => void): () => void;
  startListening(): Promise<void>;
  stopListening(): Promise<void>;
  refreshPairCode(): Promise<void>;
  respondOffer(offerId: string, accept: boolean): Promise<void>;
  sendFiles(target: string, files: PickedFile[]): Promise<SendOutcome>;
  /** Continue an interrupted send. Pass a fresh `target` if the old pair code has expired. */
  resumeSend?(id: string, target?: string): Promise<SendOutcome>;
  transferAction(id: string, action: TransferAction): Promise<void>;
  updateSettings(patch: Partial<Settings>): Promise<Settings>;
  chooseDownloadDir(): Promise<string | null>;
  openPath(path: string): Promise<void>;
  showInFolder(path: string): Promise<void>;
  clearHistory(): Promise<void>;
  bluetoothPaired(): Promise<BluetoothPairedResult>;
  startBluetooth(): Promise<void>;
  stopBluetooth(): Promise<void>;
  sendBluetooth(address: string, files: PickedFile[]): Promise<SendOutcome>;
}
