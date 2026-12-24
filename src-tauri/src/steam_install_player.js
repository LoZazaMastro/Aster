function bindPlayer(player, page) {
    const client = globalThis.SteamClient, root = globalThis.g_FriendsUIApp;
    const reader = client?.WebChat;
    let active = Number.isSafeInteger(player) && player > 0 && player <= 0xffffffff &&
        Number.isSafeInteger(page) && page > 0;
    const current = () => {
        try {
            active = active && globalThis.SteamClient === client && root === globalThis.g_FriendsUIApp &&
                Math.trunc(performance.timeOrigin) === page && (root == null ?
                    reader === client.WebChat && typeof reader?.GetCurrentUserAccountID === "function" :
                    root.IsLoadedInClientSharedJSContext() === true &&
                    root.CMInterface.steamid.GetAccountID() === player && root.FriendStore.self.accountid === player);
        } catch { active = false; }
        return active;
    };
    const verify = async () => {
        if (!current()) return false;
        // A missing second reader is never a way around conflicting identities.
        if (root == null) {
            try {
                if (await reader.GetCurrentUserAccountID() !== player) active = false;
            } catch { active = false; }
        }
        return current();
    };
    return { current, verify };
}
