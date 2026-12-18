import { useSurfaceDialog } from "../surface";
import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useId, useRef, useState } from "react";
import { api, type BluetoothPin, type ConnectedController, type NearbyDevice, type NearbyDeviceKind } from "../api";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { browserPadProfile } from "../padProfiles";
import { toast } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterLoader } from "./AsterLoader";
import { AsterSearching } from "./AsterSearching";
import { DEVICE_ICONS } from "./deviceIcons";
import { PadHomeGlyph } from "./Glyph";
import { HintBar } from "./Hints";
import { AccountCard } from "./AccountCard";
import { ease, screenEntryDuration } from "../motion";
import "./action-confirmation.css";
import "./store-install-dialog.css";
import "./installed-games-dialog.css";
import { backdropDismiss } from "./backdropDismiss";
import { PanelList, type PanelRow } from "./PanelList";
import { ShortcutGlyph } from "./ShortcutGlyph";
import { TextPrompt } from "./TextPrompt";
import "./devices-panel.css";
import { controllerAnnouncedSince } from "../controllerNotice";

/** Request 104: the controllers connected now, read again every few seconds while the section is open,
 *  so one switched on or unplugged shows up without leaving Settings. */
export function useConnectedControllers(active: boolean) {
  const [controllers, setControllers] = useState<ConnectedController[] | null>(null);
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!active) return;
    let live = true;
    let timer = 0;
    const read = () => api.connectedControllers()
      .then((found) => { if (live) setControllers(found); })
      .catch(() => { if (live) setControllers((previous) => previous ?? []); })
      .finally(() => { if (live) timer = window.setTimeout(read, 5000); });
    void read();
    return () => { live = false; window.clearTimeout(timer); };
  }, [active, round]);
  return { controllers, refresh: () => setRound((n) => n + 1) };
}

/** The controller's own Home button: Xbox, PlayStation, 8BitDo or the house of the others. A wheel
 *  without a brand Home shows Tabler's steering wheel. */
export function ControllerMark({ controller }: { controller: ConnectedController }) {
  const hex = (n: number) => n.toString(16).padStart(4, "0");
  const profile = browserPadProfile(`${controller.name} (Vendor: ${hex(controller.vendorId)} Product: ${hex(controller.productId)})`);
  if (controller.kind === "wheel" && profile.family === "generic") {
    return <span className="devices-mark"><ShortcutGlyph icon={DEVICE_ICONS.wheel} /></span>;
  }
  return <span className="devices-mark"><PadHomeGlyph profile={profile} size={1.25} /></span>;
}

/** How long a paired controller has to show up and announce itself before the plain message is shown. */
const PAIRED_NOTICE_WAIT_MS = 5000;

/** Tabler's Bluetooth mark, the leading icon of «Connect new controller». */
export function BluetoothMark() {
  return <span className="devices-mark"><ShortcutGlyph icon={DEVICE_ICONS.bluetooth} /></span>;
}

export function connectionLabel(controller: ConnectedController) {
  return controller.connection === "bluetooth" ? t("Bluetooth")
    : controller.connection === "wireless" ? t("Wireless receiver")
    : t("Cable");
}

/** How this controller comes off, for its row's explanation and for A: it depends on how it is connected
 *  (9 Dec: every row said «if it is paired over Bluetooth», cable and 2.4 GHz pads too). */
export function controllerHelp(controller: ConnectedController) {
  const name = controller.name || t("Controller");
  return controller.bluetoothId ? t("{name} is paired over Bluetooth. Select it to unpair it.", { name })
    : controller.connection === "wired" ? t("{name} is connected by cable: unplug it to disconnect it.", { name })
    : controller.connection === "bluetooth" ? t("Windows does not list {name} among its paired devices, so Aster cannot unpair it.", { name })
    : t("{name} uses its own receiver: switch it off or remove the receiver to disconnect it.", { name });
}

/** What A on a controller row does: Bluetooth ones can be unpaired; the others say how they come off. */
export function controllerAction(controller: ConnectedController, unpair: (controller: ConnectedController) => void) {
  if (controller.bluetoothId) return unpair(controller);
  toast(controllerHelp(controller), "info");
}

export function UnpairConfirmation({ controller, close, done }: { controller: ConnectedController; close: () => void; done: () => void }) {
  return <ActionConfirmation title={t("Unpair {name}?", { name: controller.name })}
    description={t("The controller disconnects from the PC. To use it again, pair it from Connect new controller.")}
    confirmLabel={t("Unpair")} icon="trash" danger showCancel priority={Layer.modal + 1} close={close}
    confirm={() => {
      if (!controller.bluetoothId) return close();
      void api.bluetoothUnpair(controller.bluetoothId)
        .then(() => toast(t("{name} unpaired", { name: controller.name }), "good"))
        .catch((error) => toast(errorText(error), "warn"))
        .finally(done);
    }} />;
}

const KIND_LABELS: Record<NearbyDeviceKind, string> = {
  gamepad: "Controller", keyboard: "Keyboard", mouse: "Mouse", headphones: "Headphones", headset: "Headset",
  speaker: "Speaker", microphone: "Microphone", phone: "Phone", computer: "Computer", watch: "Watch", tv: "TV",
  printer: "Printer", other: "Bluetooth device",
};

// The watcher belongs to the open panel. Send start/stop in order even if it is closed and
// reopened before the native start has returned.
let discoveryCommands = Promise.resolve();
function queueDiscovery(command: () => Promise<void>) {
  const result = discoveryCommands.then(command);
  discoveryCommands = result.catch(() => {});
  return result;
}

/** How soon the search starts again when Windows stops it, or after it failed (Bluetooth off, say). */
const RESCAN_MS = 1500;
const RETRY_MS = 4000;

/** «Connect new controller»: the Bluetooth search runs for as long as the window is open, starting again
 *  by itself whenever Windows stops it (request 107: no X to search again); devices join the list as they
 *  answer; A pairs. A keyboard's code is shown here, or asked for here. */
export function BluetoothPairing({ onClose, onPaired }: { onClose: () => void; onPaired: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const present = useIsPresent();
  const reduced = useReducedMotion();
  useSurfaceDialog(dialog);
  // Keep what is behind the pop-up from taking input while it fades out.
  useInput(() => "silent", Layer.modal, !present);
  const [devices, setDevices] = useState<NearbyDevice[]>([]);
  const [scanning, setScanning] = useState(true);
  /** Why the search cannot run right now; it keeps being retried. */
  const [failure, setFailure] = useState<string | null>(null);
  const again = useRef<number | undefined>(undefined);
  const [pairing, setPairing] = useState<string | null>(null);
  const [pin, setPin] = useState<BluetoothPin | null>(null);
  const pairingRef = useRef<string | null>(null);
  const open = useRef(false);
  const scanRequest = useRef(0);
  const listenersReady = useRef(Promise.resolve());
  /** A new search, keeping the devices already listed: the new one finds them again. */
  const restart = () => {
    window.clearTimeout(again.current);
    const request = ++scanRequest.current;
    const ready = listenersReady.current;
    setScanning(true);
    void queueDiscovery(async () => {
      await ready;
      if (open.current && request === scanRequest.current) await api.bluetoothScan();
    }).then(() => {
      if (open.current && request === scanRequest.current) setFailure(null);
    }, (error) => {
      if (!open.current || request !== scanRequest.current) return;
      setFailure(errorText(error));
      later(RETRY_MS);
    });
  };
  /** Search again after `ms`, unless the window has closed or a pairing is under way by then. */
  const later = (ms: number) => {
    window.clearTimeout(again.current);
    again.current = window.setTimeout(() => { if (open.current && !pairingRef.current) restart(); }, ms);
  };
  useEffect(() => {
    open.current = true;
    const registrations: Promise<void>[] = [];
    const registered = (ready: Promise<void>) => { registrations.push(ready); };
    const stops = [
      api.on("aster-bluetooth-found", (payload) => {
        const device = payload as NearbyDevice;
        setDevices((list) => list.some((item) => item.id === device.id)
          ? list.map((item) => item.id === device.id ? device : item) : [...list, device]);
      }, registered),
      api.on("aster-bluetooth-lost", (payload) => {
        if (pairingRef.current !== payload) setDevices((list) => list.filter((item) => item.id !== payload));
      }, registered),
      // Windows stopped the search: it starts again by itself while the window is open.
      api.on("aster-bluetooth-scan", (payload) => { if (payload !== true && open.current && !pairingRef.current) later(RESCAN_MS); }, registered),
      api.on("aster-bluetooth-pin", (payload) => setPin(payload as BluetoothPin), registered),
    ];
    listenersReady.current = Promise.all(registrations).then(() => {});
    void listenersReady.current.catch(() => {});
    restart();
    return () => {
      open.current = false;
      window.clearTimeout(again.current);
      scanRequest.current++;
      stops.forEach((stop) => stop());
      void queueDiscovery(() => api.bluetoothScanStop()).catch(() => {});
      if (pairingRef.current) void api.bluetoothPin(null);
    };
    // The search starts once, as the window opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const pair = (device: NearbyDevice) => {
    if (pairingRef.current) return;
    pairingRef.current = device.id;
    window.clearTimeout(again.current);
    scanRequest.current++;
    setPairing(device.id);
    setScanning(false);
    void discoveryCommands
      .then(async () => {
        if (!open.current) return;
        const pairedAt = Date.now();
        await api.bluetoothPair(device.id);
        // A controller that comes on is announced by its own notice, Home mark and battery (request 105); the
        // plain message stays only for a device that never shows up as a controller (a headset, say).
        window.setTimeout(() => {
          if (!controllerAnnouncedSince(pairedAt)) toast(t("{name} paired", { name: device.name }), "good");
        }, PAIRED_NOTICE_WAIT_MS);
        if (open.current) onPaired();
      })
      .catch((error) => toast(errorText(error), "warn"))
      .finally(() => {
        pairingRef.current = null;
        if (!open.current) return;
        setPairing(null);
        setPin(null);
        restart();
      });
  };

  const busy = pairing !== null;
  // Devices Windows cannot name or place (beacons such as «S37 57D4 LE», a thermometer) go after the controllers,
  // keyboards and headsets someone came here to add; the order inside each group stays the order they answered.
  const ordered = [...devices.filter((device) => device.kind !== "other"), ...devices.filter((device) => device.kind === "other")];
  const rows: PanelRow[] = ordered.map((device) => ({
    id: device.id,
    label: device.name,
    detail: t(KIND_LABELS[device.kind]),
    leading: <span className="devices-mark"><ShortcutGlyph icon={DEVICE_ICONS[device.kind]} /></span>,
    value: pairing === device.id ? <AsterLoader micro decorative /> : undefined,
    disabled: busy && pairing !== device.id,
    hint: "Pair",
    run: () => pair(device),
  }));
  if (failure && !busy) rows.unshift({ id: "bluetooth-unavailable", readOnly: true, label: t("Bluetooth not available"), detail: failure, leading: <BluetoothMark /> });
  const discovery = <AnimatePresence>{scanning && !failure && <motion.div key="discovery" className="devices-search-status"
    initial={false} exit={{ opacity: 0 }}>
    <AsterSearching caption={t("Searching for Bluetooth devices…")} delay={0} />
  </motion.div>}</AnimatePresence>;

  const title = t("Connect new controller");
  const close = () => { if (present && !busy) onClose(); };
  const active = present && !pin;
  // Andrea, 9 Dec (request 104): a pop-up over Settings, not a page of its own. The card is the one of
  // «Manage installed games»: title, a line of help, the list that scrolls, the search under it.
  return <dialog ref={dialog} className="action-confirm store-install-dialog installed-games-dialog devices-pairing-dialog" aria-labelledby={titleId}
    onCancel={(event) => { event.preventDefault(); if (!pin) close(); }}>
    <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <div className="keyflow store-install-scrim" {...backdropDismiss(() => { if (active) close(); })}>
        <div className="keyflow-card account-card account-card-compact store-install-card installed-games-card" inert={!active} tabIndex={-1}>
          <header className="installed-games-heading">
            <h2 className="keyflow-title" id={titleId}>{title}</h2>
            <p className="keyflow-intro">{t("Put the controller in pairing mode.")}</p>
          </header>
          <PanelList title={title} rows={rows} active={active} syncFocus embedded themedScroll
            onClose={close} inputPriority={Layer.modal}>{discovery}</PanelList>
        </div>
      </div>
      <HintBar />
    </motion.div>
    {pin?.mode === "enter" && <TextPrompt title={t("Pairing code for {name}", { name: pin.name })} hint={t("Type the code the device shows")}
      initial="" maxLength={16} inputPriority={Layer.modal + 2}
      onDone={(value) => { setPin(null); void api.bluetoothPin(value?.trim() ? value.trim() : null); }} />}
    <AnimatePresence>{pin && pin.mode !== "enter" && <PairingCode key={pin.pin ?? ""} pin={pin} close={() => setPin(null)} />}</AnimatePresence>
  </dialog>;
}

/** The code a keyboard types to pair (or the one to compare), big enough to read from the sofa, in the
 *  same card as Aster's confirmations. B hides it; the pairing goes on until the device answers. */
function PairingCode({ pin, close }: { pin: BluetoothPin; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const reduced = useReducedMotion();
  useSurfaceDialog(dialog);
  return <dialog ref={dialog} className="action-confirm devices-pin" aria-label={t("Pairing code")}
    onCancel={(event) => { event.preventDefault(); close(); }}>
    <motion.div className="action-confirm-layer" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
      transition={{ duration: reduced ? 0 : screenEntryDuration, ease }}>
      <AccountCard role="alertdialog" title={t("Pairing code")} inputPriority={Layer.modal + 2} onClose={close} actions={[]}
        intro={pin.mode === "display"
          ? t("Type this code on {name}, then press Enter on it.", { name: pin.name })
          : t("Check that {name} shows the same code.", { name: pin.name })}>
        <output className="devices-pin-code">{pin.pin}</output>
        <AsterLoader caption={t("Waiting for {name}…", { name: pin.name })} />
      </AccountCard>
      <HintBar />
    </motion.div>
  </dialog>;
}
