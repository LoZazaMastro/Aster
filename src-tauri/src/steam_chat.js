// Called only in the existing desktop SharedJSContext. Never show a chat dialog,
// activate a tab (which marks messages read), or fall back to a Steam URI.
async ({ self, peer, action, text }) => {
    try {
        const app = window.g_FriendsUIApp;
        const session = () => location.origin + location.pathname === "https://steamloopback.host/index.html"
            && document.title === "SharedJSContext"
            && window.g_FriendsUIApp === app && app?.IsLoadedInClientSharedJSContext() === true
            && app.CMInterface.steamid.GetAccountID() === self && app.FriendStore.self.accountid === self;
        // Why Steam said no, as a short code for Aster's log: never a name, a number of an account or a text.
        const fail = code => ({ error: String(code).replace(/\d{6,}/g, "#").slice(0, 96) });
        const first = checks => { for (const [code, test] of checks) { try { if (!test()) return code; } catch { return code + "!"; } } };
        if (peer === self) return fail("contact-is-self");
        if (!session()) return fail("session:" + first([
            ["not-steams-shared-context", () => location.origin + location.pathname === "https://steamloopback.host/index.html" && document.title === "SharedJSContext"],
            ["friends-interface-missing", () => !!app],
            ["friends-interface-not-loaded", () => app.IsLoadedInClientSharedJSContext() === true],
            ["steam-signed-in-with-another-account", () => app.CMInterface.steamid.GetAccountID() === self && app.FriendStore.self.accountid === self]]));

        const voice = app.VoiceStore;
        const inCall = () => voice?.GetActiveOneOnOneVoiceChatAccountID?.() === peer
            && voice.IsVoiceActiveForFriend?.(peer) === true;
        // A friend can go offline or be removed during a call. Ending that exact
        // call should remain possible even when chat history is unavailable.
        if (action === "leave") {
            if (!inCall()) return voice?.IsAnyVoiceActive?.() === false ? { active: false } : fail("call:another-call-is-active");
            voice.OnUserEndVoiceChat();
            return { active: inCall() };
        }

        const allowed = () => session() && app.ready_to_render === true
            && app.CMInterface.BIsConnected() === true
            && app.ParentalStore.BIsFriendsBlocked() === false
            && app.SettingsStore.IsSteamInTournamentMode() === false;
        if (!allowed()) return fail("steam:" + first([
            ["friends-not-ready-to-render", () => app.ready_to_render === true],
            ["steam-offline", () => app.CMInterface.BIsConnected() === true],
            ["family-view-blocks-friends", () => app.ParentalStore.BIsFriendsBlocked() === false],
            ["tournament-mode", () => app.SettingsStore.IsSteamInTournamentMode() === false]]));
        const store = app.ChatStore;
        const friend = app.FriendStore.GetPlayer(peer);
        const trusted = () => allowed() && app.ChatStore === store
            && app.FriendStore.GetPlayer(peer) === friend && friend.accountid === peer
            && friend.is_friend === true && friend.is_blocked === false;
        if (!trusted()) return fail("friend:" + first([
            ["unknown-to-steam", () => !!friend && friend.accountid === peer],
            ["not-a-friend", () => friend.is_friend === true],
            ["blocked", () => friend.is_blocked === false]]));
        const chat = store.GetFriendChat(peer);
        const verified = () => trusted() && store.GetFriendChat(peer, false) === chat
            && chat.accountid_partner === peer && chat.chat_partner === friend
            && !chat.BIsSenderSuspicious?.(peer);
        if (!verified()) return fail("chat:" + first([
            ["no-chat-object", () => !!chat && store.GetFriendChat(peer, false) === chat],
            ["chat-of-another-partner", () => chat.accountid_partner === peer && chat.chat_partner === friend],
            ["sender-flagged-suspicious-by-steam", () => !chat.BIsSenderSuspicious?.(peer)]]));

        if (action === "send") {
            if (typeof text !== "string" || !text.trim() || Array.from(text).length > 500
                || /^\s*\//u.test(text) || /[\[\]\p{Cc}]/u.test(text)) return fail("send:text-not-allowed");
            if (typeof chat.SendChatMessageInternal !== "function") return fail("send:steam-function-missing");
            // Public SendChatMessage queues locally and swallows errors. The
            // operation below resolves to None (0) only on server acknowledgement.
            const status = await chat.SendChatMessageInternal(text);
            if (status !== 0) return fail("send:steam-status-" + String(status).slice(0, 12));
            return verified() ? true : fail("send:chat-changed-after-sending");
        }

        const available = () => app.VoiceStore === voice && voice && !inCall()
            && typeof voice.InitiateFriendChat === "function" && typeof voice.OnUserEndVoiceChat === "function"
            && typeof voice.GetActiveOneOnOneVoiceChatAccountID === "function"
            && typeof voice.IsVoiceActiveForFriend === "function"
            && chat.BIsVoiceAllowed?.() === true && voice.IsAnyVoiceActive?.() === false
            && voice.IsMicTestActive?.() === false && voice.GetActiveOneOnOneVoiceChatAccountID() === 0
            && voice.BPartnerHasRequestedAndIsInOneOnOneChat?.(peer) === false
            && /\bChrome\/\d+/.test(navigator.userAgent);
        const permitted = async () => {
            try {
                if (!available()) return false;
                const permission = await navigator.permissions.query({ name: "microphone" });
                return permission.state === "granted" && !!available();
            } catch { return false; }
        };
        if (action === "join") {
            if (!await permitted() || !verified() || !available()) {
                let mic = "unknown";
                try { mic = (await navigator.permissions.query({ name: "microphone" })).state; } catch { /* stays unknown */ }
                return fail("call:" + (first([
                    ["voice-store-missing", () => !!voice && app.VoiceStore === voice],
                    ["already-in-this-call", () => !inCall()],
                    ["steam-voice-functions-missing", () => ["InitiateFriendChat", "OnUserEndVoiceChat",
                        "GetActiveOneOnOneVoiceChatAccountID", "IsVoiceActiveForFriend"].every(name => typeof voice[name] === "function")],
                    ["voice-not-allowed-with-this-friend", () => chat.BIsVoiceAllowed?.() === true],
                    ["another-voice-chat-active", () => voice.IsAnyVoiceActive?.() === false && voice.GetActiveOneOnOneVoiceChatAccountID() === 0],
                    ["microphone-test-running", () => voice.IsMicTestActive?.() === false],
                    ["friend-is-already-calling", () => voice.BPartnerHasRequestedAndIsInOneOnOneChat?.(peer) === false],
                    ["steam-page-not-chromium", () => /\bChrome\/\d+/.test(navigator.userAgent)],
                    ["microphone-permission-" + mic, () => mic === "granted"]]) ?? "chat-changed"));
            }
            voice.InitiateFriendChat(peer);
            // Steam may enter the connecting state on the next audio callback.
            for (let n = 0; n < 20 && !inCall() && session(); n++)
                await new Promise(resolve => setTimeout(resolve, 50));
            return session() && inCall() ? { active: true } : fail("call:not-connected-after-one-second");
        }

        if (action !== "history") return fail("unknown-action");
        const until = app.GetServerRTime32();
        if (!Number.isSafeInteger(until) || until <= 0) return fail("history:no-server-time");
        const response = await chat.GetMessagesFromTimeRange(0, 0, until + 1, 0, 50);
        if (!Array.isArray(response?.messages)) return fail("history:steam-gave-no-message-list");
        if (!verified()) return fail("history:chat-changed-while-reading");
        const messages = [];
        let concealed = 0;
        for (const entry of response.messages.slice(-30)) {
            const { unAccountID: sender, rtTimestamp: timestamp, strMessage: body } = entry;
            if (sender !== self && sender !== peer) return fail("history:message-from-a-third-account");
            if (!Number.isSafeInteger(timestamp) || timestamp <= 0 || typeof body !== "string") continue;
            // Treat a complete lobby tag as an informational label. A chat line is
            // never an instruction to join a session, follow a link or run a command.
            const raw = body.replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "").trim();
            const lobby = /^\[lobbyinvite\s+appid="([1-9]\d{0,7})"\s+lobbyid="[1-9]\d{15,19}"\s*\]\s*\[\/lobbyinvite\]$/i.exec(raw)
                ?? /^\[lobbyinvite\s+lobbyid="[1-9]\d{15,19}"\s+appid="([1-9]\d{0,7})"\s*\]\s*\[\/lobbyinvite\]$/i.exec(raw);
            if (lobby && Number(lobby[1]) < 0x1000000) {
                messages.push({ mine: sender === self, timestamp, text: "", invite: Number(lobby[1]) });
                continue;
            }
            // Mixed, incomplete and unsupported invitations can carry connection
            // details. Conceal them, and do not reveal text behind a spoiler.
            const sensitive = /\[\s*\/?\s*(?:lobbyinvite|gameinvite|tradeofferlink|spoiler)\b|\blobbyid\s*=|steam:\/\/(?:joinlobby|connect|run|rungameid)\/|\+connect(?:_lobby)?\s/i;
            if (sensitive.test(raw)) concealed++;
            const text = sensitive.test(raw) ? "…" : raw.replace(/\[\/?(?:b|i|u|s|emoticon|code)\]/gi, "").trim();
            if (text) messages.push({ mine: sender === self, timestamp, text: Array.from(text).slice(0, 1000).join("") });
        }
        const canVoice = await permitted();
        if (!verified()) return fail("history:chat-changed-while-reading");
        const voiceActive = inCall();
        if (app.VoiceStore !== voice) return fail("history:voice-store-changed");
        let elsewhere = false;
        if (!voiceActive && !canVoice) {
            try {
                const other = voice?.GetActiveOneOnOneVoiceChatAccountID?.();
                elsewhere = Number.isSafeInteger(other) && other > 0 && other <= 0xffffffff
                    && other !== peer && other !== self && voice.IsAnyVoiceActive?.() === true
                    && voice.IsVoiceActiveForFriend?.(other) === true;
            } catch { /* Optional voice details must not prevent reading messages. */ }
        }
        return { messages, voiceActive, canVoice: voiceActive || canVoice, elsewhere, total: response.messages.length, concealed,
            canSend: typeof chat.SendChatMessageInternal === "function" };
    } catch (error) {
        return { error: ("exception:" + String(error?.name ?? "") + ":" + String(error?.message ?? "")).replace(/\d{6,}/g, "#").slice(0, 96) };
    }
}
