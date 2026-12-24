import { currentRightStick } from "../input";

export type VisualLevels ={ energy: number; bass: number; mid: number; treble: number };
export type VisualInput = { playing: boolean; camera: number; readLevels?: () => VisualLevels };

const quiet: VisualLevels = { energy: 0, bass: 0, mid: 0, treble: 0 };

export function readVisualLevels({ playing, readLevels }: Pick<VisualInput, "playing" | "readLevels">, reduced = false) {
  return playing && !reduced ? readLevels?.() ?? quiet : quiet;
}

// Convert the original per-frame easing into a time-based easing at any refresh rate.
export function visualResponse(response: number, delta: number) {
  return 1 - Math.pow(1 - response, delta * 60);
}

// Now Playing's original D-pad easing and Aster's analog stick share the camera.
export function manualRotation(input: { current: VisualInput }) {
  let yaw = 0;
  let pitch = 0;
  let stickYaw = 0;
  let stickPitch = 0;
  const axis = (value = 0) => {
    const magnitude = Math.abs(value);
    return magnitude < .18 ? 0 : ((magnitude - .18) / .82) ** 1.45 * Math.sign(value);
  };
  return (delta: number) => {
    if (document.getElementById("steam-license")) return { yaw, pitch };
    // Andrea, 16 Dec: the stick stopped turning the particles once Aster read the pad natively, and the
    // first pad in the WebView's list could be one at rest. The stick Aster reads comes first, then
    // whichever WebView pad is tilted the most.
    let { x, y } = currentRightStick();
    if (Math.hypot(x, y) < .18) for (const pad of navigator.getGamepads?.() ?? []) {
      if (!pad?.connected || pad.axes.length < 4) continue;
      const [, , padX = 0, padY = 0] = pad.axes;
      if (Math.hypot(padX, padY) > Math.hypot(x, y)) ({ x, y } = { x: padX, y: padY });
    }
    stickYaw += axis(x) * delta * 1.7;
    stickPitch = Math.max(-1.55, Math.min(1.55, stickPitch + axis(y) * delta * 1.45));
    const step = delta > 0 ? Math.min(1, delta * 7) : 1;
    yaw += (input.current.camera + stickYaw - yaw) * step;
    pitch += (stickPitch - pitch) * step;
    return { yaw, pitch };
  };
}
