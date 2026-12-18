(async (bridge, calls, expectedAccount, origin, path) => {
    if (window !== window.top || location.origin !== origin || location.pathname !== path) return;
    const report = result => location.replace(bridge + "#" + encodeURIComponent(JSON.stringify(result)));
    const config = document.querySelector("#application_config[data-userinfo]");
    let account;
    try {
        account = JSON.parse(config?.getAttribute("data-userinfo") || "null");
    } catch {}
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
    const request = async ({ method, input, accountScoped, post }) => {
        const args = Uint8Array.from(atob(input), ch => ch.charCodeAt(0));
        const packet = new Uint8Array(args.length + (accountScoped ? steamIdField.length : 0));
        if (accountScoped) packet.set(steamIdField);
        packet.set(args, packet.length - args.length);
        const url = new URL("/um/Player/" + method + "/", location.origin);
        const options = {
            credentials: "same-origin",
            redirect: "error",
            headers: { Accept: "application/octet-stream" },
            signal: AbortSignal.timeout(7000),
        };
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
            return { status, result, body: bytes.length <= 768 * 1024 ? encodeBytes(bytes) : null };
        } catch {
            return { status: 0 };
        }
    };
    const answers = await Promise.all(calls.map(async call => {
        const first = await request(call);
        if (first.status !== 0 && first.status < 500) return first;
        await new Promise(resolve => setTimeout(resolve, 350));
        return request(call);
    }));
    report({ steamId, answers });
})
