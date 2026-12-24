import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { api, type Network, type NetworkAddress, type NetworkDetails, type NetworkStatus, type NearbyNetwork } from "../api";
import { errorText, t } from "../i18n";
import { Layer } from "../input";
import { toast } from "../store";
import { ActionConfirmation } from "./ActionConfirmation";
import { AsterLoader } from "./AsterLoader";
import { AsterSearching } from "./AsterSearching";
import { PanelList, type PanelRow } from "./PanelList";
import { SettingsContext } from "./SettingsContext";
import { PopupCard } from "./SettingsPopup";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { TextPrompt } from "./TextPrompt";
import "./devices-panel.css";

/** The networks of this PC, read again every few seconds while they are on screen. */
export function useNetworks(active: boolean) {
  const [status, setStatus] = useState<NetworkStatus | null>(null);
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!active) return;
    let live = true;
    let timer = 0;
    const read = () => api.networkStatus()
      .then((found) => { if (live) setStatus(found); }, () => {})
      .finally(() => { if (live) timer = window.setTimeout(read, 4000); });
    void read();
    return () => { live = false; window.clearTimeout(timer); };
  }, [active, round]);
  return { status, setStatus, refresh: () => setRound((n) => n + 1) };
}

export const networkRowId = (network: Network) => `network-${network.kind === "wifi" ? "wifi" : "cable"}:${network.id}`;
export const networkState = (network: Network) => t(network.state === "internet" ? "Connected" : network.state === "local" ? "Connected, no internet"
  : network.state === "off" ? "Off" : "Not connected");

const signalIcon = (signal: number) => signal >= 70 ? "network-signal-3" : signal >= 45 ? "network-signal-2" : signal >= 20 ? "network-signal-1" : "network-signal-0";
/** A Wi-Fi password: the least and the most Windows takes. */
const PASSWORD_MIN = 8;
const PASSWORD_MAX = 64;
const SCAN_MS = 12000;

type Asking = { kind: "password"; network: NearbyNetwork } | { kind: "name" } | { kind: "hiddenPassword"; name: string };

/** «Connect to a Wi-Fi network»: the networks around, searched for as long as the window is open. A joins one,
 *  asking for its password when it needs it. */
export function WifiJoin({ onClose, onJoined }: { onClose: () => void; onJoined: () => void }) {
  const present = useIsPresent();
  const [networks, setNetworks] = useState<NearbyNetwork[]>();
  const [blocked, setBlocked] = useState(false);
  const [joining, setJoining] = useState<string | null>(null);
  const [asking, setAsking] = useState<Asking | null>(null);
  const open = useRef(true);

  useEffect(() => {
    open.current = true;
    let timer = 0;
    let searched = 0;
    // Windows takes a few seconds to answer a search: it is asked now and then, the list is read in between.
    const read = () => {
      const scan = Date.now() - searched >= SCAN_MS;
      if (scan) searched = Date.now();
      void api.networkNearby(scan).then((found) => {
        if (!open.current) return;
        setNetworks(found.networks);
        setBlocked(found.blocked);
      }, () => {}).finally(() => { if (open.current) timer = window.setTimeout(read, 3000); });
    };
    read();
    return () => { open.current = false; window.clearTimeout(timer); };
  }, []);

  async function attempt(id: string, name: string, action: () => Promise<void>, retry?: Asking) {
    if (joining) return;
    setJoining(id);
    try {
      await action();
      toast(t("Connected to {name}", { name }), "good");
      if (open.current) { onJoined(); onClose(); }
    } catch (error) {
      toast(errorText(error), "warn");
      if (open.current && retry) setAsking(retry);
    } finally { if (open.current) setJoining(null); }
  }
  const locked = (network: NearbyNetwork) => network.security.startsWith("wpa");
  const choose = (network: NearbyNetwork) => {
    if (network.saved) {
      const saved = network.saved;
      void attempt(network.id, network.name, () => api.networkConnect(saved), locked(network) ? { kind: "password", network } : undefined);
    } else if (locked(network)) setAsking({ kind: "password", network });
    else void attempt(network.id, network.name, () => api.networkJoin({ name: network.name, id: network.id, security: network.security }));
  };
  const withPassword = (network: NearbyNetwork, password: string) => {
    const saved = network.saved;
    void attempt(network.id, network.name, () => saved ? api.networkPassword(saved, password)
      : api.networkJoin({ name: network.name, id: network.id, security: network.security, password }), { kind: "password", network });
  };

  const rows: PanelRow[] = (networks ?? []).map((network) => ({
    id: network.id, label: network.name, leading: <SettingsShortcutIcon id={signalIcon(network.signal)} />,
    value: joining === network.id ? <AsterLoader micro decorative /> : network.connected ? t("Connected") : network.saved ? t("Saved")
      : network.security === "unsupported" ? t("Not supported") : locked(network) ? <SettingsShortcutIcon id="network-locked" /> : t("No password"),
    disabled: joining !== null && joining !== network.id, readOnly: network.connected || network.security === "unsupported",
    hint: "Connect", run: () => choose(network),
  }));
  if (blocked) rows.unshift({ id: "network-permission", label: t("Let Aster see nearby networks"), leading: <SettingsShortcutIcon id="network-permission" />,
    disabled: joining !== null, run: () => void api.networkLocationSettings().catch((error) => toast(errorText(error), "warn")) });
  if (networks) rows.push({ id: "network-other", label: t("Another network"), leading: <SettingsShortcutIcon id="network-other" />,
    value: joining === "network-other" ? <AsterLoader micro decorative /> : undefined, disabled: joining !== null && joining !== "network-other",
    run: () => setAsking({ kind: "name" }) });

  const title = t("Connect to a Wi-Fi network");
  const close = () => { if (present && !joining) onClose(); };
  const active = present && !asking;
  // The page's own pop-up card, not a modal <dialog>: the keyboard for the password opens over it.
  return <>
    <PopupCard label={title} heading={title} active={active} onClose={close} className="devices-pairing-dialog"
      intro={t(blocked ? "Windows shows nearby networks only to apps allowed to use your location. Allow it, or enter the network's name."
        : "Choose a network. If it needs a password, Aster asks for it.")}>
      <PanelList title={title} rows={rows} active={active} syncFocus embedded themedScroll onClose={close} inputPriority={Layer.modal}>
        <AnimatePresence>{!blocked && !rows.some((row) => row.id !== "network-other") && <motion.div key="search" className="devices-search-status"
          initial={false} exit={{ opacity: 0 }}><AsterSearching caption={t("Searching for Wi-Fi networks…")} delay={0} /></motion.div>}</AnimatePresence>
      </PanelList>
    </PopupCard>
    {asking?.kind === "name" && <TextPrompt key="name" title={t("Network name")} hint={t("Write it exactly as it is, capital letters included.")} initial="" maxLength={32}
      inputPriority={Layer.modal + 2} onDone={(name) => setAsking(name ? { kind: "hiddenPassword", name } : null)} />}
    {asking && asking.kind !== "name" && <TextPrompt key="password" masked maxLength={PASSWORD_MAX} initial="" inputPriority={Layer.modal + 2}
      title={t("Password for {name}", { name: asking.kind === "password" ? asking.network.name : asking.name })}
      hint={t(asking.kind === "password" ? "At least 8 characters." : "At least 8 characters. Leave it empty if the network has no password.")}
      onDone={(password) => {
        const wanted = asking;
        setAsking(null);
        if (password === null || wanted.kind === "password" && !password) return;
        if (password && password.length < PASSWORD_MIN) { toast(t("A Wi-Fi password has at least 8 characters."), "warn"); setAsking(wanted); return; }
        if (wanted.kind === "password") withPassword(wanted.network, password);
        else void attempt("network-other", wanted.name, () => api.networkJoin({ name: wanted.name, ...(password ? { password } : {}) }), wanted);
      }} />}
  </>;
}

type Form = { automatic: boolean; ip: string; mask: string; gateway: string; dnsAutomatic: boolean; dns: [string, string] };
const formOf = (address: NetworkAddress): Form => ({
  automatic: address.automatic, ip: address.ip ?? "", mask: address.mask ?? "", gateway: address.gateway ?? "",
  dnsAutomatic: address.dnsAutomatic, dns: [address.dns[0] ?? "", address.dns[1] ?? ""],
});
type Field = "ip" | "mask" | "gateway" | "dns1" | "dns2";
const FIELDS: Record<Field, string> = { ip: "IP address", mask: "Subnet mask", gateway: "Gateway", dns1: "Preferred DNS server", dns2: "Alternate DNS server" };

function speed(bits: number) {
  const megabits = bits / 1e6;
  return megabits >= 1000 ? `${Number((megabits / 1000).toFixed(1))} Gbps` : `${Math.round(megabits)} Mbps`;
}

/** Settings → System → one network: what can be done with it, its addresses, and what Windows says of it. */
export function NetworkSettings({ network, wifiOff, refresh, onClose }: { network: Network; wifiOff: boolean; refresh: () => void; onClose: () => void }) {
  const [details, setDetails] = useState<NetworkDetails>();
  const [form, setForm] = useState<Form>();
  const [busy, setBusy] = useState<string | null>(null);
  const [asking, setAsking] = useState<Field | "password" | null>(null);
  const [removing, setRemoving] = useState(false);
  const alive = useRef(true);
  const wifi = network.kind === "wifi";
  const connected = network.state === "internet" || network.state === "local";
  // What was typed in the form stays while the rest is read again.
  const typed = useRef(false);

  const load = () => api.networkDetails(network.id).then((found) => {
    if (!alive.current) return;
    setDetails(found);
    if (!typed.current) setForm(found.address ? formOf(found.address) : undefined);
  });
  useEffect(() => {
    alive.current = true;
    let timer = 0;
    const read = () => void load().catch(() => {}).finally(() => { if (alive.current) timer = window.setTimeout(read, 5000); });
    read();
    return () => { alive.current = false; window.clearTimeout(timer); };
    // Read again when the network connects or disconnects.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [network.id, network.state]);

  async function perform(id: string, action: () => Promise<void>, done?: () => void) {
    if (busy) return;
    setBusy(id);
    try { await action(); done?.(); }
    catch (error) { toast(errorText(error), "warn"); }
    finally {
      if (alive.current) { await load().catch(() => {}); setBusy(null); }
      refresh();
    }
  }
  const change = (next: Partial<Form>) => { typed.current = true; setForm((before) => before && { ...before, ...next }); };
  const icon = (id: string) => <SettingsShortcutIcon id={id} />;
  const toggle = (id: string, label: string, on: boolean, action: () => Promise<void>): PanelRow => ({
    id, label: t(label), leading: icon(id), checked: on, disabled: busy !== null && busy !== id, hint: "Change", run: () => void perform(id, action),
    value: busy === id ? <AsterLoader micro decorative /> : <span aria-hidden="true" className={`switch${on ? " on" : ""}`}><span /></span>,
  });
  const choice = (id: string, label: string, value: string, options: [string, string][], select: (value: string) => void): PanelRow => ({
    id, label: t(label), leading: icon(id), disabled: busy !== null && busy !== id,
    choice: { value, options: options.map(([option, name]) => ({ id: option, label: t(name) })), onSelect: (next) => { if (next !== value) select(next); } },
  });
  const read = (id: string, label: string, value?: string | null): PanelRow[] => value ? [{ id, label: t(label), leading: icon(id), value, readOnly: true }] : [];
  const field = (id: Field, value: string): PanelRow => ({
    id: `network-${id}`, label: t(FIELDS[id]), leading: icon(`network-${id}`), value, disabled: busy !== null, hint: "Edit", run: () => setAsking(id),
  });

  const address = details?.address;
  const changed = !!form && !!address && JSON.stringify(form) !== JSON.stringify(formOf(address));
  const working = (id: string) => busy === id ? <AsterLoader micro decorative /> : undefined;
  const rows: PanelRow[] = [
    connected ? { id: wifi ? "network-disconnect" : "network-turn-off", label: t(wifi ? "Disconnect" : "Turn off this connection"), leading: icon("network-disconnect"),
      value: working("disconnect"), disabled: busy !== null, run: () => void perform("disconnect", () => api.networkDisconnect(network.id)) }
      : { id: wifi ? "network-connect" : "network-turn-on", label: t(wifi ? "Connect" : "Turn on this connection"), leading: icon("network-connect"),
        value: working("connect"), disabled: busy !== null || wifi && wifiOff, run: () => void perform("connect", () => api.networkConnect(network.id)) },
  ];
  if (details) {
    if (details.autoConnect !== null && !network.managed) rows.push(toggle("network-auto", "Connect automatically", details.autoConnect,
      () => api.networkAutoConnect(network.id, !details.autoConnect)));
    if (details.metered !== null) rows.push(toggle("network-metered", "Metered connection", details.metered, () => api.networkMetered(network.id, !details.metered)));
    if (details.category === "private" || details.category === "public") rows.push(choice("network-type", "Network type", details.category,
      [["private", "Private"], ["public", "Public"]], (value) => void perform("network-type", () => api.networkPrivate(network.id, value === "private"))));
    if (details.randomAddress && !network.managed) rows.push(choice("network-random", "Random hardware address", details.randomAddress,
      [["off", "Off"], ["on", "On"], ["daily", "Change every day"]], (mode) => void perform("network-random", () => api.networkRandomAddress(network.id, mode))));
    if (details.hasPassword && !network.managed) rows.push({ id: "network-password", label: t("Change password"), leading: icon("network-password"),
      value: working("password"), disabled: busy !== null, run: () => setAsking("password") });
    if (form && address) {
      const first = rows.length;
      rows.push(choice("network-ip-mode", "IP address", form.automatic ? "automatic" : "manual", [["automatic", "Automatic"], ["manual", "Manual"]],
        // A fixed address needs its own DNS servers: Windows has no router to ask for them.
        (value) => change(value === "automatic" ? { automatic: true } : { automatic: false, dnsAutomatic: false })));
      if (!form.automatic) rows.push(field("ip", form.ip), field("mask", form.mask), field("gateway", form.gateway));
      if (form.automatic) rows.push(choice("network-dns-mode", "DNS servers", form.dnsAutomatic ? "automatic" : "manual",
        [["automatic", "Automatic"], ["manual", "Manual"]], (value) => change({ dnsAutomatic: value === "automatic" })));
      if (!form.dnsAutomatic) rows.push(field("dns1", form.dns[0]), field("dns2", form.dns[1]));
      if (changed) rows.push({ id: "network-save", label: t("Save changes"), leading: icon("network-save"), value: working("save"), disabled: busy !== null,
        run: () => void perform("save", () => api.networkAddress(network.id, { ...form, dns: form.dns.filter(Boolean) }), () => { typed.current = false; }) });
      rows[first] = { ...rows[first], sectionTitle: t("IP address and DNS") };
    }
    const facts = [
      ...read("network-security", "Security", details.security),
      ...(address ? [
        ...(form?.automatic ? [...read("network-fact-ip", "IP address", address.ip), ...read("network-fact-mask", "Subnet mask", address.mask),
          ...read("network-fact-gateway", "Gateway", address.gateway)] : []),
        ...(form?.dnsAutomatic ? read("network-fact-dns", "DNS servers", address.dns.join(", ")) : []),
        ...read("network-ipv6", "IPv6 address", address.ipv6), ...read("network-mac", "Hardware address (MAC)", address.mac),
        ...(address.speed > 0 ? read("network-speed", "Speed", speed(address.speed)) : []),
      ] : []),
      ...read("network-adapter", "Network adapter", details.adapter),
    ];
    if (facts.length) rows.push({ ...facts[0], sectionTitle: t("Properties") }, ...facts.slice(1));
    if (wifi && !network.managed) rows.push({ id: "network-remove", label: t("Remove network"), leading: icon("network-remove"), value: working("remove"),
      disabled: busy !== null, sectionTitle: facts.length ? t("Saved network") : undefined, run: () => setRemoving(true) });
  }

  const current = !form || !asking || asking === "password" ? "" : asking === "dns1" ? form.dns[0] : asking === "dns2" ? form.dns[1] : form[asking];
  return <>
    <PanelList title={network.name} settingsRows canonical themedScroll active={!asking && !removing} onClose={onClose} rows={rows}
      context={(row) => <SettingsContext item={{ id: row.id, label: row.label }} />}>
      {!details && <AsterLoader delay={200} decorative />}
    </PanelList>
    {asking && <TextPrompt key={asking} masked={asking === "password"} maxLength={asking === "password" ? PASSWORD_MAX : 15} initial={current} inputPriority={Layer.modal + 2}
      title={t(asking === "password" ? "Password for {name}" : FIELDS[asking], { name: network.name })} hint={asking === "password" ? t("At least 8 characters.") : ""}
      onDone={(value) => {
        const wanted = asking;
        setAsking(null);
        if (value === null) return;
        if (wanted !== "password") {
          change(wanted === "dns1" ? { dns: [value, form?.dns[1] ?? ""] } : wanted === "dns2" ? { dns: [form?.dns[0] ?? "", value] } : { [wanted]: value });
        } else if (value.length < PASSWORD_MIN) toast(t("A Wi-Fi password has at least 8 characters."), "warn");
        else void perform("password", () => api.networkPassword(network.id, value), () => toast(t("Connected to {name}", { name: network.name }), "good"));
      }} />}
    <AnimatePresence>{removing && <ActionConfirmation key="remove" danger showCancel icon="trash" priority={Layer.modal + 2} title={t("Remove {name}?", { name: network.name })}
      description={t("This PC forgets the network and its password. To use it again you will have to enter the password.")} confirmLabel={t("Remove")}
      close={() => setRemoving(false)} confirm={() => { setRemoving(false); void perform("remove", () => api.networkForget(network.id), onClose); }} />}</AnimatePresence>
  </>;
}
