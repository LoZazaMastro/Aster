import { useSyncExternalStore } from "react";

const listeners = new Set<() => void>();
let openReaders = 0;

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
const isOpen = () => openReaders > 0;

export function useNewsReaderOpen() {
  return useSyncExternalStore(subscribe, isOpen);
}

export function registerOpenNewsReader() {
  if (++openReaders === 1) listeners.forEach((listener) => listener());
  return () => {
    if (--openReaders === 0) listeners.forEach((listener) => listener());
  };
}
