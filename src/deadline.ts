/**
 * `work`'s answer, or `fallback()` when `work` hasn't answered after `ms`. A failure of `work` before
 * then is passed on as it is. `work` itself keeps going: a caller that still wants its late answer
 * keeps its own hold on it.
 */
export function withDeadline<T>(work: Promise<T>, ms: number, fallback: () => T): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => resolve(fallback()), ms);
    work.then(
      (value) => { clearTimeout(timer); resolve(value); },
      (reason) => { clearTimeout(timer); reject(reason); },
    );
  });
}
