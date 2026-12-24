import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { api, isTauri } from "./api";

export type ControllerDriverId = "xbox-one" | "xbox-360";
/** "restart": Windows has the driver, but it does not answer until the PC is restarted. */
export type ControllerDriver = { id: ControllerDriverId; state: "installed" | "restart" | "missing"; version?: string | null };
export type ControllerDriverProgress = { id: ControllerDriverId; phase: "download" | "verify" | "consent" | "install"; received: number; total: number };

/** The two drivers behind «Use controller as Xbox One controller», as Windows reports them. `drivers` is null until read. */
export const useControllerDrivers = create<{ drivers: ControllerDriver[] | null; progress: ControllerDriverProgress | null; error: { id: ControllerDriverId; text: string } | null }>(() => ({
  drivers: null, progress: null, error: null,
}));

let listening = false;

export async function refreshControllerDrivers() {
  if (!isTauri) return [];
  if (!listening) {
    listening = true;
    void listen<ControllerDriverProgress>("controller-driver-progress", ({ payload }) => {
      // A late event must not bring the bar back once the install has ended.
      if (useControllerDrivers.getState().progress) useControllerDrivers.setState({ progress: payload });
    });
  }
  const drivers = await invoke<ControllerDriver[]>("controller_drivers_status").catch(() => null);
  if (drivers) useControllerDrivers.setState({ drivers });
  return drivers ?? [];
}

/** Whether the driver can be used now. Asks Windows again: it may have been installed outside Aster. */
export async function controllerDriverReady(id: ControllerDriverId) {
  if (!isTauri) return true;
  const drivers = await refreshControllerDrivers();
  // Unreadable is not «missing»: the game's own launch decides then, as before.
  return !drivers.length || drivers.some((driver) => driver.id === id && driver.state === "installed");
}

/** Downloads, checks and installs one driver; Windows asks for permission once. Returns whether a restart is wanted. */
export async function installControllerDriver(id: ControllerDriverId) {
  if (useControllerDrivers.getState().progress) return false;
  useControllerDrivers.setState({ progress: { id, phase: "download", received: 0, total: 0 }, error: null });
  try {
    const outcome = await invoke<{ status: ControllerDriver; restartRequired: boolean }>("controller_driver_install", { id });
    api.log("info", `controller driver ${id}: shown as ${outcome.status.state}`);
    return outcome.restartRequired;
  } catch (error) {
    useControllerDrivers.setState({ error: { id, text: String(error) } });
    throw error;
  } finally {
    useControllerDrivers.setState({ progress: null });
    await refreshControllerDrivers();
  }
}
