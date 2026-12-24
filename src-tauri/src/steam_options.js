// Steam's «how do you want to start this game» window, read and answered through its own page. Its «Play» and
// «Cancel» are plain boxes without a button role, so accessibility can never tell what they are.
// Nothing is pressed unless the window still says exactly what the player was shown.
function options({appid, press, expected}) {
    const overview = globalThis.appStore?.GetAppOverviewByAppID?.(appid);
    const popups = globalThis.g_PopupManager?.m_mapPopups;
    if (!overview || typeof popups?.values !== "function") return {status: "unsupported"};
    const clean = text => String(text ?? "").replace(/\s+/g, " ").trim();
    const found = [];
    for (const popup of popups.values()) {
        let page;
        try { page = popup?.m_popup?.document; } catch { continue; }
        if (!page?.body || clean(page.title) !== clean(overview.display_name)) continue;
        const ways = [...page.querySelectorAll('input[type="radio"][name="LaunchOption"]')];
        if (ways.length) found.push({page, ways});
    }
    if (found.length !== 1) return {status: found.length ? "unsupported" : "missing"};
    const {page, ways} = found[0];
    const label = way => clean([...page.querySelectorAll("label")].find(item => item.htmlFor === way.id)?.textContent);
    const clickable = item => {
        const key = Object.keys(item).find(name => name.startsWith("__reactProps$"));
        return key !== undefined && typeof item[key]?.onClick === "function";
    };
    const last = ways[ways.length - 1];
    const follows = item => (last.compareDocumentPosition(item) & 4) !== 0;
    // The window ends with the two of them side by side: start, then cancel.
    const pressable = [...page.body.querySelectorAll("div, button")].filter(item => follows(item) && clickable(item)
        && clean(item.textContent) && ![...item.querySelectorAll("*")].some(clickable));
    const [start, cancel] = pressable.slice(-2);
    if (!start || !cancel || start.parentElement !== cancel.parentElement || start.parentElement.children.length !== 2)
        return {status: "unsupported"};
    const items = [
        ...ways.map(way => ({item: way, name: label(way), kind: "radio", selected: way.checked === true, enabled: !way.disabled})),
        {item: start, name: clean(start.textContent), kind: "button", selected: null, enabled: true},
        {item: cancel, name: clean(cancel.textContent), kind: "button", selected: null, enabled: true},
    ];
    if (items.length > 32 || items.some(({name}) => !name || name.length > 300)
        || new Set(items.map(({name}) => name)).size !== items.length) return {status: "unsupported"};
    const controls = items.map(({item, ...rest}) => rest);
    if (press === null) return {status: "read", title: clean(page.title), controls};
    // Field by field: the two lists are written by different programs, and the order of an object's names is
    // not the same in both (23 Dec: compared as text they never matched, so no choice was ever pressed).
    // Which way is selected matters only for «Play»: choosing a way is right whatever was selected before.
    const starting = items[press]?.kind === "button";
    const shape = list => JSON.stringify((Array.isArray(list) ? list : []).map(item =>
        [item?.name, item?.kind, starting ? item?.selected ?? null : null, item?.enabled]));
    if (shape(controls) !== shape(expected) || !items[press]) return {status: "changed"};
    items[press].item.click();
    return {status: "pressed"};
}
