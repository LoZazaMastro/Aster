// Steam displays a separate launch progress window for external shortcuts.
// Use the desktop Library's Play action only when the local game is ready.
async function play({ appid, user, expires, submit }) {
    const root = window.g_FriendsUIApp;
    const apps = globalThis.SteamClient?.Apps;
    if (!root) return { status: submit ? "changed" : "unsupported" };
    const current = () => {
        try {
            return document.title === "SharedJSContext" &&
                location.origin + location.pathname === "https://steamloopback.host/index.html" &&
                root === window.g_FriendsUIApp && apps === globalThis.SteamClient?.Apps &&
                root.IsLoadedInClientSharedJSContext() === true && root.CMInterface.steamid.GetAccountID() === user &&
                root.FriendStore.self.accountid === user;
        } catch {
            return false;
        }
    };
    if (!current()) return { status: "changed" };
    if (typeof apps?.GetActiveGameActions !== "function") return { status: "unsupported" };
    const readiness = () => {
        if (typeof apps.RunGame !== "function" || typeof apps.GetLaunchOptionsForApp !== "function" ||
            typeof window.appStore?.GetAppOverviewByAppID !== "function") return "unsupported";
        try {
            const game = window.appStore.GetAppOverviewByAppID(appid);
            const local = game?.selected_per_client_data;
            if (game?.appid !== appid || game.app_type !== 1 || game.GetGameID() !== String(appid) ||
                game.installed !== true || game.BIsAppBlocked() !== false ||
                game.BIsSelectedClientLocal() !== true || game.BIsPerClientDataLocal(local) !== true)
                return "ineligible";
            return local?.display_status === 11 ? "ready" : "state";
        } catch {
            return "unsupported";
        }
    };
    const before = readiness();

    // Never let a slow options query hide an active prompt until the probe times out.
    const loadOptions = async () => {
        try { return await apps.GetLaunchOptionsForApp(appid); }
        catch { return null; }
    };
    const choices = before === "ready" ? loadOptions() : null;
    let actions;
    try {
        actions = await apps.GetActiveGameActions();
    } catch {
        return { status: current() ? "unsupported" : "changed" };
    }
    if (!current()) return { status: "changed" };
    if (!Array.isArray(actions)) return { status: "unsupported" };
    if (actions.some(a => a == null || a.bWaitingForUI || String(a.gameid) === String(appid) ||
        a.strActionName === "LaunchApp")) return { status: "busy" };
    if (before === "unsupported") return { status: before };
    const options = await choices;
    if (!current()) return { status: "changed" };
    if (readiness() !== before) return { status: "changed" };
    if (before !== "ready") return { status: before };
    if (!Array.isArray(options)) return { status: "unsupported" };
    if (options.length !== 1 || !options[0] || options[0].bIsVRLaunchOption) return { status: "options" };
    if (!current()) return { status: "changed" };
    if (Date.now() >= expires) return { status: "late" };
    if (!submit) return { status: "ready" };

    // Same option sentinel and source as the desktop Play button. Steam retains
    // control of all prompts, including newly required licences or launch choices.
    apps.RunGame(String(appid), "", -1, 100);
    return { status: "submitted" };
}
