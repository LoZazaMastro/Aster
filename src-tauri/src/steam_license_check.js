async function check({appid, action, folder, location, expires, held = false}) {
    const current = () => Date.now() < expires;
    if (!Number.isSafeInteger(appid) || appid <= 0 || appid > 0xffffffff ||
        !Number.isSafeInteger(expires) || !current()) return false;
    const client = globalThis.SteamClient;
    const verify = async () => {
        if (action !== null) {
            if (!Number.isSafeInteger(action) || action <= 0) return false;
            const apps = client?.Apps;
            // That this action is this game's launch, stopped at its agreement, is read from Steam's own log
            // before this runs. The page only has to agree on which game the action belongs to: the other
            // names it gives can be missing or belong to an earlier step of the same launch.
            // Steam's list can fail or come in another shape while it waits on the player (Batman: Arkham
            // City, 23 Dec: nothing readable, twice). Then it says nothing, and Steam's log has the word.
            let active = null;
            try {
                const listed = await apps.GetActiveGameActions();
                if (listed != null && typeof listed[Symbol.iterator] === "function") active = Array.from(listed);
            } catch {}
            if (!current()) return false;
            // Once Aster has taken over a verified prompt, another launch of the
            // same game (including from Steam itself) invalidates that ticket.
            if (held) return active === null || active.every(item => item && item.nGameActionID !== action &&
                item.gameid !== String(appid) && item.gameid !== appid && item.gameid != null);
            if (active === null) return true;
            const jobs = active.filter(item => item?.nGameActionID === action);
            return jobs.length <= 1 && jobs.every(item => (item.gameid == null || String(item.gameid) === String(appid))
                && (!item.strActionName || item.strActionName === "LaunchApp"));
        }

        if (!Number.isSafeInteger(folder) || folder < 0 ||
            typeof location !== "string" || !/^[a-z]:[\\/]/i.test(location)) return false;
        const folders = await client.InstallFolder.GetInstallFolders();
        if (!current() || !Array.isArray(folders)) return false;
        const matching = folders.filter(f => f?.nFolderIndex === folder || f?.strFolderPath === location);
        if (matching.length !== 1 || matching[0].bIsMounted !== true ||
            matching[0].nFolderIndex !== folder || matching[0].strFolderPath !== location) return false;
        // The global manager may have moved on while Steam returned the folder list.
        const info = await client.Installs.GetInstallManagerInfo();
        if (!current() || info?.eInstallState !== 8 || info.bIsBackupInstall ||
            info.currentAppID !== appid || info.iInstallFolder !== folder) return false;
        const lists = [info.rgApps, info.rgAppIDs].filter(list => list !== undefined);
        return lists.length > 0 && lists.every(list =>
            Array.isArray(list) && list.length === 1 && list[0]?.nAppID === appid);
    };

    // The details callback is not guaranteed to run after cancellation.
    let timer;
    try {
        const timeout = new Promise(resolve => {
            timer = setTimeout(() => resolve(false), Math.max(0, expires - Date.now()));
        });
        return await Promise.race([verify(), timeout]) && current();
    } catch {
        return false;
    } finally {
        clearTimeout(timer);
    }
}
