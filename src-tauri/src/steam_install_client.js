async function install(request, bindPlayer, mark = () => {}) {
    const { Installs: api, InstallFolder: storage } = globalThis.SteamClient ?? {};
    const { appid, location } = request;
    const deadline = Math.min(request.expires ?? Infinity, Date.now() + 8000);
    if (!storage?.GetInstallFolders) return { status: "unavailable" };
    const folders = async () => (await storage.GetInstallFolders()).filter(f =>
        f.bIsMounted === true && Number.isSafeInteger(f.nFolderIndex) && f.nFolderIndex >= 0 &&
        typeof f.strFolderPath === "string" && /^[a-z]:[\\/]/i.test(f.strFolderPath));
    const mounted = await folders();
    if (appid === undefined) {
        return { libraries: mounted.map(f => ({
            location: f.strFolderPath,
            isDefault: f.bIsDefaultFolder === true,
            freeBytes: Number.isSafeInteger(f.nFreeSpace) && f.nFreeSpace >= 0 ? f.nFreeSpace : null
        })) };
    }
    if (!Number.isSafeInteger(appid) || appid <= 0 || !api?.OpenInstallWizard ||
        !api.GetInstallManagerInfo || !api.CancelInstall || !api.ContinueInstall) return { status: "unavailable" };
    if (mounted.some(f => f.vecApps?.some(a => a.nAppID === appid))) return { status: "present" };
    const path = location;
    const index = mounted.find(f => f.strFolderPath === path)?.nFolderIndex;
    const matches = list => index !== undefined &&
        list.filter(f => f.strFolderPath === path || f.nFolderIndex === index).length === 1 &&
        list.some(f => f.strFolderPath === path && f.nFolderIndex === index);
    if (!matches(mounted)) return { status: "storage" };

    // The manager is global. Never adopt a dialog the player opened separately.
    // Failed (15) is a modal awaiting acknowledgement, not an idle manager.
    const idle = state => [0, 14, 16].includes(state);
    const ours = info => {
        if (!info || info.bIsBackupInstall) return false;
        // ShowConfig lists the requested games before a current game is necessarily
        // selected. EULAs and all other prompts must also name the exact current app.
        const configuring = info.eInstallState === 7 &&
            (info.currentAppID === 0 || info.currentAppID === undefined);
        if (!configuring && info.currentAppID !== appid) return false;
        // Desktop uses rgApps, older clients expose the same objects as rgAppIDs.
        const lists = [info.rgApps, info.rgAppIDs].filter(list => list !== undefined);
        return lists.length > 0 && lists.every(list =>
            Array.isArray(list) && list.length === 1 && list[0]?.nAppID === appid);
    };
    const replying = Object.hasOwn(request, "license");
    const page = Math.trunc(globalThis.performance?.timeOrigin);
    // CancelInstall and ContinueInstall act on the current global wizard. A
    // matching game and folder alone cannot identify it after an account switch.
    const player = bindPlayer(request.player, replying ? request.page : page);
    const sessionMatches = () => player.current() && api === globalThis.SteamClient?.Installs;
    if (replying && !sessionMatches()) return { status: "unavailable" };
    if (replying && (typeof request.license !== "boolean" || request.folder !== index)) {
        return { status: "confirmation" };
    }
    const readManager = async () => {
        if (!await player.verify()) return null;
        const info = await api.GetInstallManagerInfo();
        return await player.verify() && sessionMatches() ? info : null;
    };
    const initial = await readManager();
    if (!sessionMatches()) return { status: "unavailable" };
    if (replying) {
        // The global wizard may have been closed or replaced while the player was reading.
        if (initial?.eInstallState !== 8 || !ours(initial) || initial.iInstallFolder !== index) {
            return { status: "busy" };
        }
    } else if (!idle(initial?.eInstallState)) return { status: "busy" };
    if (Date.now() >= deadline) return { status: "timeout" };
    let sent = replying;
    let diskBytes;
    // CancelInstall is a command, not an acknowledgement. Steam can clear the
    // target fields on None (0) or Canceled (16). Complete (14) is not a cancel.
    const dismiss = async (before, expires) => {
        const until = Math.min(expires, Date.now() + 1000);
        if (!sessionMatches() || Date.now() >= until) return false;
        try {
            await api.CancelInstall();
            while (Date.now() < until) {
                const info = await readManager();
                if (!info || Date.now() >= until || info.bIsBackupInstall) return false;
                if (info.eInstallState === 0 || info.eInstallState === 16) {
                    if (![undefined, 0, appid].includes(info.currentAppID)) return false;
                    return [info.rgApps, info.rgAppIDs].every(list => list === undefined ||
                        Array.isArray(list) && (list.length === 0 || list.length === 1 && list[0]?.nAppID === appid));
                }
                if (!ours(info) || info.eInstallState !== before.eInstallState ||
                    info.iInstallFolder !== before.iInstallFolder) return false;
                await new Promise(resolve => setTimeout(resolve, Math.min(65, until - Date.now())));
            }
        } catch {
            // A lost response must never trigger another command on this global manager.
        }
        return false;
    };
    const stop = async status => {
        // Never repeat an EULA response or cancel an ambiguous submission.
        if (replying) return { status };
        const latest = await readManager();
        // Before ShowConfig was advanced nothing is submitted, so a wizard still loading
        // (Setup, WaitLicense, WaitAppInfo, WaitLegacyCDKeys) is not ambiguous either.
        // Left alone it would open its dialog after Aster has released the window order.
        const loading = !sent && [1, 2, 5, 12].includes(latest?.eInstallState);
        if (Date.now() < deadline + 1000 && ours(latest) && (loading || [3, 4, 6, 7, 8, 11, 13].includes(latest.eInstallState))) {
            await dismiss(latest, deadline + 1000);
        }
        return { status };
    };
    try {
        if (!sessionMatches() || Date.now() >= deadline) return { status: "unavailable" };
        mark(replying ? "reply" : "open");
        if (!replying) {
            await api.OpenInstallWizard([appid], "0");
        } else if (!request.license) {
            return { status: await dismiss(initial, deadline) ? "canceled" : "failed" };
        } else {
            // Aster has already verified the exact agreements and recorded the player's consent.
            await api.ContinueInstall();
        }
        while (Date.now() < deadline) {
            const info = await readManager();
            const state = info?.eInstallState;
            if (sent && state === 0) {
                mark("submitted");
                return { status: "submitted", diskBytes };
            }
            if (!sent && idle(state) && state === initial.eInstallState && info.currentAppID === initial.currentAppID) {
                // Steam can still be reporting the previous, completed wizard.
            } else if (info?.currentAppID && info.currentAppID !== appid) {
                return { status: "busy" };
            } else if (state === 15) {
                if (!ours(info)) return { status: "busy" };
                const code = info.eAppError;
                const selected = sent && info.iInstallFolder === index;
                const failed = await readManager();
                let error = null;
                if (Date.now() < deadline && failed?.eInstallState === 15 && ours(failed)) {
                    // Attribute a refusal only to an advanced wizard for the selected folder.
                    // The client uses EAppUpdateError here, not the general Steam result codes.
                    if (selected && failed.iInstallFolder === index &&
                        Number.isSafeInteger(code) && code > 0 && code <= 56 && failed.eAppError === code) {
                        error = code;
                    }
                    // This is the client's own OK action for the failed installation.
                    await dismiss(failed, deadline);
                }
                return { status: "failed", error: sessionMatches() ? error : null };
            } else if (state === 16) {
                return { status: "failed" };
            } else if (sent && (state === 9 || state === 14) && ours(info)) {
                mark("submitted");
                return { status: "submitted", diskBytes };
            } else if (sent && state === 8) {
                if (!ours(info) || info.iInstallFolder !== index) return { status: "busy" };
                if (!replying) {
                    if (!matches(await folders())) return stop("storage");
                    const latest = await readManager();
                    if (!ours(latest) || latest.eInstallState !== 8 || latest.iInstallFolder !== index) {
                        return { status: "busy" };
                    }
                    if (Date.now() >= deadline) break;
                    if (!sessionMatches() || Date.now() >= deadline) return { status: "unavailable" };
                    mark("license");
                    return { status: "license", folder: index, diskBytes, page };
                }
            } else if (state === 7 && !sent) {
                if (!ours(info)) return { status: "busy" };
                mark("config");
                if (info.iInstallFolder !== index) {
                    if (!info.bCanChangeInstallFolder || !api.SetInstallFolder ||
                        !matches(await folders())) return stop("storage");
                    const current = await readManager();
                    if (!ours(current) || current.eInstallState !== 7) return stop("confirmation");
                    if (Date.now() >= deadline) break;
                    if (!sessionMatches() || Date.now() >= deadline) return { status: "unavailable" };
                    mark("select");
                    await api.SetInstallFolder(index);
                }
                if (!matches(await folders())) return stop("storage");
                const current = await readManager();
                if (!ours(current) || current.eInstallState !== 7) return stop("confirmation");
                if (current.iInstallFolder !== index) return stop("storage");
                const count = v => typeof v === "string" && /^[0-9]+$/.test(v) ? Number(v) : v;
                const need = count(current.nDiskSpaceRequired), free = count(current.nDiskSpaceAvailable);
                const reserved = request.reserved ?? 0, local = request.localFree ?? free;
                if (![need, free, reserved, local].every(n => Number.isSafeInteger(n) && n >= 0) || need === 0) {
                    return stop("failed");
                }
                if (Math.min(free, local) - reserved <= need) return stop("space");
                diskBytes = need;
                if (Date.now() >= deadline) break;
                // Steam checks the license, including a borrowed Steam Families copy.
                // Advance only ShowConfig. An EULA requires a separate response from Aster.
                if (!sessionMatches() || Date.now() >= deadline) return { status: "unavailable" };
                sent = true;
                mark("advance");
                await api.ContinueInstall();
            } else if (![0, 1, 2, 5, 7, 12].includes(state)) {
                return stop("confirmation");
            }
            await new Promise(resolve => setTimeout(resolve, 65));
        }
    } catch {
        return stop("failed");
    }
    return stop("timeout");
}
