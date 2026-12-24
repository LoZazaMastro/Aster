(async (bridge, calls, expectedAccount, origin, path) => {
    if (window !== window.top || location.origin !== origin || location.pathname !== path) return;
    const report = result => location.replace(bridge + "#" + encodeURIComponent(JSON.stringify(result)));
    const readAccount = () => {
        const config = document.querySelector("#application_config[data-userinfo]");
        try {
            return JSON.parse(config?.getAttribute("data-userinfo") || "null");
        } catch { return null; }
    };
    const account = readAccount();
    if (account?.logged_in === false) {
        report({ loginRequired: true });
        return;
    }
    const steamId = account?.steamid;
    if (account?.logged_in !== true || typeof steamId !== "string" || !/^\d{17}$/.test(steamId)) {
        report({});
        return;
    }
    if (expectedAccount && steamId !== expectedAccount) {
        report({ steamId });
        return;
    }

    const sameAccount = () => {
        if (window !== window.top || location.origin !== origin || location.pathname !== path) return false;
        const current = readAccount();
        return current?.logged_in === true && current.steamid === steamId;
    };
    const encodeBytes = bytes => {
        let text = "";
        for (let i = 0; i < bytes.length; i += 8192) {
            text += String.fromCharCode(...bytes.subarray(i, i + 8192));
        }
        return btoa(text);
    };
    const steamIdField = [8];
    for (let value = BigInt(steamId); ; value >>= 7n) {
        const more = value >= 128n;
        steamIdField.push(Number(value & 127n) | (more ? 128 : 0));
        if (!more) break;
    }
    // A same-origin community page that answers JSON. Only the reply's bytes go back to Aster.
    const page = async path => {
        if (!expectedAccount || origin !== "https://steamcommunity.com" || path !== "/textfilter/ajaxgetfriendslist") {
            return { status: 400 };
        }
        try {
            const response = await fetch(new URL(path, location.origin), {
                credentials: "same-origin",
                redirect: "error",
                cache: "no-store",
                headers: { Accept: "application/json" },
                signal: AbortSignal.timeout(7000),
            });
            const status = response.status;
            if (!response.ok || !(response.headers.get("Content-Type") || "").toLowerCase().includes("json")) return { status };
            const bytes = new Uint8Array(await response.arrayBuffer());
            return { status, result: 1, body: bytes.length <= 768 * 1024 ? encodeBytes(bytes) : null };
        } catch {
            return { status: 0 };
        }
    };
    const request = async ({ method, input, accountScoped, post, page: path }) => {
        if (path) return page(path);
        const args = Uint8Array.from(atob(input), ch => ch.charCodeAt(0));
        const packet = new Uint8Array(args.length + (accountScoped ? steamIdField.length : 0));
        if (accountScoped) packet.set(steamIdField);
        packet.set(args, packet.length - args.length);
        const service = method === "GetFamilyGroupForUser" || method === "GetSharedLibraryApps" ? "FamilyGroups" : "Player";
        const url = new URL("/um/" + service + "/" + method + "/", location.origin);
        const options = {
            credentials: "same-origin",
            redirect: "error",
            headers: { Accept: "application/octet-stream" },
            signal: AbortSignal.timeout(7000),
        };
        if (service === "FamilyGroups" || method === "GetOwnedGames" || method === "GetPlayerLinkDetails") options.cache = "no-store";
        if (post) {
            options.method = "POST";
            options.body = packet;
            options.headers["Content-Type"] = "application/octet-stream";
        } else {
            url.searchParams.set("input_protobuf_encoded", encodeBytes(packet));
        }
        try {
            const response = await fetch(url, options);
            const status = response.status;
            const result = Number(response.headers.get("x-eresult"));
            const type = response.headers.get("Content-Type") || "";
            if (!response.ok || result !== 1 || !type.startsWith("application/octet-stream")) {
                return { status, result };
            }
            const bytes = new Uint8Array(await response.arrayBuffer());
            if (bytes.length <= 768 * 1024) return { status, result, body: encodeBytes(bytes) };
            // Keep the navigation payload bounded even for large shared catalogs.
            if (method === "GetSharedLibraryApps" && bytes.length <= 4 * 1024 * 1024 && typeof CompressionStream === "function") {
                const stream = new Response(bytes).body.pipeThrough(new CompressionStream("gzip"));
                const gzip = new Uint8Array(await new Response(stream).arrayBuffer());
                if (gzip.length <= 768 * 1024) {
                    const body = encodeBytes(gzip);
                    if (encodeURIComponent(body).length <= 1_590_000) return { status, result, body, gzip: true };
                }
            }
            return { status, result, body: null };
        } catch {
            return { status: 0 };
        }
    };
    const answers = await Promise.all(calls.map(async call => {
        const first = await request(call);
        if (first.status !== 0 && first.status < 500) return first;
        await new Promise(resolve => setTimeout(resolve, 350));
        if (!sameAccount()) return { status: 0 };
        return request(call);
    }));
    if (location.origin === origin && location.pathname === path && window === window.top) {
        report(sameAccount() ? { steamId, answers } : {});
    }
})
