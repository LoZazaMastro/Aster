import { useSyncExternalStore } from "react";
import type { ControllerBattery, NativePad, NativePadState, PadProfile } from "./padProfiles";

export type { ControllerBattery } from "./padProfiles";

export type ControllerBatteryItem = {
  id: number;
  player: number;
  name: string | null;
  battery: ControllerBattery;
  /** Which Home button the pad has, for the same marks as its connection notice (request 114). */
  profile: PadProfile;
};

const unknownBattery: ControllerBattery = { kind: "unknown" };
const LOW_BATTERY_PERCENT = 20;
const REARM_BATTERY_PERCENT = 25;
const noPads: readonly NativePad[] = [];
const listeners = new Set<() => void>();
const warned = new Set<number>();
let sequence = -1;
let inventory = noPads;
let snapshot: readonly ControllerBatteryItem[] = [];

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function useControllerBatteries() {
  return useSyncExternalStore(subscribe, controllerBatteriesSnapshot);
}

export function controllerBatteriesSnapshot() {
  return snapshot;
}

export function displayedControllerPercent(percent: number) {
  return Math.floor(percent);
}

function sameBattery(old: ControllerBattery, current: ControllerBattery) {
  if (old.kind !== current.kind) return false;
  if (old.kind === "percent" && current.kind === "percent") {
    return old.percent === current.percent && old.charging === current.charging;
  }
  if (old.kind === "level" && current.kind === "level") return old.level === current.level;
  return true;
}

export function applyControllerBatteries(state: NativePadState, identify: (pad: NativePad) => PadProfile): ControllerBatteryItem[] {
  if (state.sequence <= sequence) return [];
  sequence = state.sequence;

  const incoming = state.available ? state.pads : noPads;
  if (incoming.length === inventory.length && incoming.every((pad, index) => {
    const old = inventory[index];
    return pad.id === old.id && pad.virtual === old.virtual && pad.name === old.name && pad.model === old.model &&
      pad.family === old.family && pad.vendorId === old.vendorId &&
      sameBattery(pad.battery ?? unknownBattery, old.battery ?? unknownBattery);
  })) return [];
  inventory = incoming;
  const pads = incoming.filter((pad) => !pad.virtual);
  const connected = new Set(pads.map((pad) => pad.id));
  const previous = new Map(snapshot.map((item) => [item.id, item]));
  const alerts: ControllerBatteryItem[] = [];

  for (const id of warned) {
    if (!connected.has(id)) warned.delete(id);
  }

  // SDL supplies pads in connection order. Surviving pads move up when a slot is freed.
  const next = pads.map((pad, index) => {
    const battery = pad.battery ?? unknownBattery;
    const name = pad.model === "8bitdo-ultimate-2c-wireless" ? "8BitDo Ultimate 2C Wireless" : pad.name;
    const old = previous.get(pad.id);
    const player = index + 1;
    const profile = identify(pad);
    const sameProfile = old?.profile.family === profile.family && old.profile.model === profile.model && old.profile.home === profile.home;
    const item = old && old.player === player && sameProfile && name === old.name && sameBattery(old.battery, battery) ? old : { id: pad.id, player, name, battery, profile };
    if (battery.kind === "percent") {
      // Re-arm above the warning threshold, so small changes in the reported charge cannot replay it.
      const percent = displayedControllerPercent(battery.percent);
      if (percent >= REARM_BATTERY_PERCENT) warned.delete(pad.id);
      if (!battery.charging && percent <= LOW_BATTERY_PERCENT && !warned.has(pad.id)) {
        warned.add(pad.id);
        alerts.push(item);
      }
    }
    return item;
  });

  if (next.length !== snapshot.length || next.some((item, index) => item !== snapshot[index])) {
    snapshot = next;
    for (const listener of listeners) listener();
  }
  return alerts;
}
