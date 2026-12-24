export type MeasuredNotice = {
  id: string;
  height: number;
  edge: number;
  priority: boolean;
  waiting: boolean;
  leaving: boolean;
};

/** Call controls have a separate slot. Keep existing rows on screen, then
 * admit waiting rows by priority and arrival. Never count an exit as free space. */
export function noticesThatFit(rows: MeasuredNotice[], available: number, hasCall: boolean) {
  const shown = new Set<string>();
  const leaving = new Set(rows.filter(row => row.leaving).map(row => row.id));
  const active = rows.filter(row => !row.waiting && !row.leaving);
  const pending = rows.filter(row => row.waiting && !leaving.has(row.id));
  // The very last surface can reach the viewport edge. Its outer transparent
  // guard is not a gap between two notifications and can fall outside.
  const last = rows.at(-1);
  if (!leaving.size && last && rows.reduce((sum, row) => sum + row.height, 0) <= available + last.edge) {
    return new Set(rows.map(row => row.id));
  }
  const priority = (a: MeasuredNotice, b: MeasuredNotice) => Number(b.priority) - Number(a.priority);
  let room = available;
  for (const row of active.sort(priority)) {
    // Nothing would ever unblock a banner taller than an empty viewport.
    if (room >= row.height || (!hasCall && !shown.size)) {
      shown.add(row.id);
      room -= row.height;
    }
  }
  if (shown.size < active.length) return shown;
  for (const row of rows) if (row.leaving) room -= row.height;
  for (const row of pending.sort(priority)) {
    if (room < row.height && (hasCall || shown.size || leaving.size)) break;
    shown.add(row.id);
    room -= row.height;
  }
  return shown;
}

type Lifetime = {
  stay: number;
  expire: () => void;
  start?: () => void;
  done?: () => void;
  timer?: ReturnType<typeof setTimeout>;
};

/** One clock per window. A replaced meter resets its timer. An interrupted
 * banner gets its full stay again, without repeating the handover to the game. */
export class NoticeClocks {
  private readonly entries = new Map<string, Lifetime>();

  put(id: string, stay: number, expire: () => void, start?: () => void, done?: () => void) {
    clearTimeout(this.entries.get(id)?.timer);
    this.entries.set(id, { stay, expire, start, done });
  }

  sync(entries: { id: string }[], visible: ReadonlySet<string>) {
    const current = new Set(entries.map(entry => entry.id));
    for (const [id, clock] of this.entries) {
      if (!current.has(id)) {
        clearTimeout(clock.timer);
        this.entries.delete(id);
        clock.done?.();
      } else if (!visible.has(id)) {
        clearTimeout(clock.timer);
        clock.timer = undefined;
      } else if (clock.timer === undefined) {
        clock.start?.();
        clock.start = undefined;
        clock.timer = setTimeout(() => {
          if (this.entries.get(id) !== clock) return;
          this.entries.delete(id);
          clock.expire();
          clock.done?.();
        }, clock.stay);
      }
    }
  }

  clear() {
    for (const clock of this.entries.values()) clearTimeout(clock.timer);
    this.entries.clear();
  }
}
