// Read only in Steam's own SharedJSContext, where the friends list already holds everything.
// Nothing is opened, marked as read, accepted or dismissed: Aster only looks.
(({ self }) => {
    try {
        const app = window.g_FriendsUIApp;
        // Why nothing can be read, as a short code for Aster's log.
        const first = checks => { for (const [code, test] of checks) { try { if (!test()) return code; } catch { return code + "!"; } } };
        const stop = first([
            ["not-steams-shared-context", () => location.origin + location.pathname === "https://steamloopback.host/index.html" && document.title === "SharedJSContext"],
            ["friends-interface-not-loaded", () => app?.IsLoadedInClientSharedJSContext?.() === true],
            ["friends-not-ready-to-render", () => app.ready_to_render === true],
            ["steam-offline", () => app.CMInterface?.BIsConnected?.() === true],
            ["steam-signed-in-with-another-account", () => app.CMInterface.steamid?.GetAccountID?.() === self && app.FriendStore?.self?.accountid === self],
            ["family-view-blocks-friends", () => app.ParentalStore?.BIsFriendsBlocked?.() === false]]);
        if (stop) return { error: stop };
        const store = app.FriendStore, chats = app.ChatStore, voice = app.VoiceStore;
        // Right after Steam signs in every friend is still offline: a list read then would
        // make the whole list "come online" on the next read.
        if (store.friends_list_ready !== true || store.m_bInitialPersonaStatesLoaded === false) return { error: "friends-list-still-loading" };
        const ids = store.all_friends_accountids;
        // Steam keeps it in an observable set, which is no instance of the browser's own Set.
        if (typeof ids?.has !== "function" || typeof ids[Symbol.iterator] !== "function" || !Number.isInteger(ids.size)) return { error: "friend-list-in-an-unknown-form" };
        if (ids.size > 2000) return { error: "more-than-2000-friends" };
        const valid = id => Number.isSafeInteger(id) && id > 0 && id <= 0xffffffff && id !== self;
        const friend = id => {
            if (!valid(id) || !ids.has(id)) return;
            const player = store.GetPlayer(id);
            return player?.accountid === id && player.is_friend === true && player.is_blocked !== true ? player : undefined;
        };
        const people = {};
        const person = (id, online) => {
            const player = friend(id);
            if (!player) return false;
            if (!people[id]) {
                const name = String(player.display_name ?? player.persona?.m_strPlayerName ?? "").trim();
                if (!name) return false;
                const hash = player.persona?.m_strAvatarHash;
                people[id] = [Array.from(name).slice(0, 64).join(""), typeof hash === "string" && /^[0-9a-f]{40}$/.test(hash) ? hash : null, false];
            }
            if (online) people[id][2] = true;
            return true;
        };

        let online = 0;
        for (const id of ids) {
            const state = friend(id)?.persona?.m_ePersonaState;
            // 0 is offline, 7 invisible: both look offline to friends.
            if (Number.isInteger(state) && state > 0 && state !== 7 && person(id, true) && ++online >= 600) break;
        }

        const time = value => Number.isSafeInteger(value) && value > 0 && value <= 0xffffffff ? value : 0;
        const messages = [];
        for (const chat of chats?.FriendChatStore?.GetUnfilteredFriendsWithUnreadMessages?.() ?? []) {
            const peer = chat?.accountid_partner;
            const count = chat.m_cUnreadChatMessages ?? chat.unread_message_count;
            if (!Number.isInteger(count) || count <= 0 || !person(peer)) continue;
            let text = null;
            const last = chat.accountid_last_message === peer ? chat.GetLastMessage?.() : undefined;
            if (typeof last === "string") {
                // An invitation, a trade or a spoiler can carry connection details or hidden text:
                // the banner then says only who wrote.
                const raw = last.replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, " ").trim();
                const sensitive = /\[\s*\/?\s*(?:lobbyinvite|gameinvite|invite|tradeofferlink|spoiler|remoteplay)\b|\blobbyid\s*=|steam:\/\/|\+connect(?:_lobby)?\s/i;
                if (raw && !sensitive.test(raw)) {
                    const plain = raw.replace(/\[\/?(?:b|i|u|s|emoticon|code|quote)[^\]]*\]/gi, "").replace(/\s+/g, " ").trim();
                    if (plain) text = Array.from(plain).slice(0, 300).join("");
                }
            }
            messages.push([peer, Math.min(count, 999), time(chat.time_last_message), text]);
            if (messages.length >= 50) break;
        }

        const games = [];
        for (const invite of chats?.GameInviteStore?.GetPendingInvites?.(id => !!friend(id)) ?? []) {
            const appid = invite?.appID;
            if (!Number.isInteger(appid) || appid <= 0 || appid >= 0x1000000 || !person(invite.unAccountIDInviter)) continue;
            games.push([invite.unAccountIDInviter, appid, time(invite.rtTimestamp)]);
            if (games.length >= 20) break;
        }

        const rooms = [];
        for (const invite of chats?.InviteStore?.GetPendingVoiceChannelInvites?.(id => !!friend(id)) ?? []) {
            if (!person(invite?.unAccountIDInviter)) continue;
            let group = null;
            try {
                const name = chats.GetChatRoomGroup?.(invite.ulChatRoomGroupID)?.name;
                if (typeof name === "string" && name.trim()) group = Array.from(name.trim()).slice(0, 80).join("");
            } catch { /* A group Aster's account has not joined may be unknown: the name is optional. */ }
            rooms.push([invite.unAccountIDInviter, time(invite.rtTimestamp), group]);
            if (rooms.length >= 20) break;
        }

        // A friend calling: Steam keeps the request until it is answered or dropped.
        const calls = [];
        const waiting = voice?.GetOneOnOneCallsWaitingForJoinOrAccept?.();
        if (typeof waiting?.keys === "function") for (const id of waiting.keys()) {
            if (voice.BPartnerHasRequestedAndIsInOneOnOneChat?.(id) !== true
                || voice.BSelfHasAcceptedOrInitiatedOneOnOneChat?.(id) === true || !person(id)) continue;
            calls.push(id);
            if (calls.length >= 10) break;
        }

        return { people, messages, games, rooms, calls, friends: ids.size };
    } catch (error) {
        return { error: ("exception:" + String(error?.name ?? "") + ":" + String(error?.message ?? "")).replace(/\d{6,}/g, "#").slice(0, 96) };
    }
})
