async function timedInstall(request, bindPlayer, install) {
    if (request.appid === undefined) return install(request, bindPlayer);

    // Keep commands independent of the clock. Each agreement reply starts a
    // separate measurement so time spent reading never counts as a client stall.
    const marks = {};
    let start, epoch, last = 0, invalid = false;
    const mark = phase => {
        if (invalid) return;
        try {
            const now = globalThis.performance.now();
            const wall = Date.now();
            if (start === undefined) {
                start = now;
                epoch = wall;
            }
            const ms = epoch + Math.floor(now - start);
            if (!Number.isSafeInteger(ms) || ms < last || Math.abs(ms - wall) > 16) {
                invalid = true;
                return;
            }
            last = marks[phase] = ms;
        } catch { invalid = true; }
    };
    const result = await install(request, bindPlayer, mark);
    if (!invalid && start !== undefined) {
        mark("finish");
        if (!invalid) result.wizardMs = marks;
    }
    return result;
}
