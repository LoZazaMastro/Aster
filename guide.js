const $ = id => document.getElementById(id), plain = html => { const d = document.createElement("div"); d.innerHTML = html.replace(/<\/(p|td|th|tr)>/g, " "); return d.textContent.replace(/\s+/g, " ").trim(); };
const esc = s => s.replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const place = (c, s) => UP + "guide/" + (c === GUIDE[0].id ? "" : c + "/") + "#" + s;
$("pick").onchange = e => location.href = e.target.value; document.querySelector(".chapters [aria-current]").scrollIntoView({ block: "nearest" }); if (!location.hash) scrollTo(0, 0);
// Search: every word must be there; a title counts more than the text.
const index = GUIDE.flatMap(c => c.sections.map(s => ({ c, s, title: s.title, text: plain(s.html) })));
const fold = s => s.toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "");
let list = [], on = 0;
function look() {
  const words = fold($("q").value).split(/\s+/).filter(Boolean), box = $("found");
  if (!words.length) { box.hidden = true; return; }
  list = index.map(e => { const t = fold(e.title), c = fold(e.c.title), x = fold(e.text); let n = 0;
    for (const w of words) { const k = (t.includes(w) ? 6 : 0) + (c.includes(w) ? 3 : 0) + (x.includes(w) ? 1 : 0); if (!k) return null; n += k; } return { ...e, n }; }).filter(Boolean).sort((a, b) => b.n - a.n).slice(0, 8);
  on = 0; const lit = s => esc(s).replace(new RegExp("(" + words.map(w => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|") + ")", "gi"), "<mark>$1</mark>");
  box.innerHTML = list.length ? list.map((e, i) => { const p = Math.max(0, fold(e.text).indexOf(words[0]) - 50), cut = (p ? "…" : "") + e.text.slice(p, p + 130) + (e.text.length > p + 130 ? "…" : "");
    return `<a href="${place(e.c.id, e.s.id)}" class="${i ? "" : "on"}"><b>${lit(e.title)}</b> <span>in ${e.c.title}</span><p>${lit(cut)}</p></a>`; }).join("") : `<p class="none">Nothing found for “${esc($("q").value)}”. Try a single word, such as controller or Steam.</p>`;
  box.hidden = false;
}
$("q").oninput = look; $("q").onfocus = look;
$("q").onkeydown = e => { const a = [...$("found").querySelectorAll("a")]; if (e.key === "Escape") { $("found").hidden = true; $("q").blur(); } if (e.key === "Enter" && a[on]) { location.href = a[on].href; $("found").hidden = true; $("q").blur(); }
  if (/^Arrow(Up|Down)$/.test(e.key) && a.length) { e.preventDefault(); a[on].classList.remove("on"); on = (on + (e.key === "ArrowDown" ? 1 : a.length - 1)) % a.length; a[on].classList.add("on"); a[on].scrollIntoView({ block: "nearest" }); } };
$("found").onclick = () => { $("found").hidden = true; };
addEventListener("pointerdown", e => { if (!e.target.closest(".find")) $("found").hidden = true; });
{ const asked = new URLSearchParams(location.search).get("q"); if (asked) { $("q").value = asked; $("q").focus(); look(); } }
addEventListener("keydown", e => { if (e.key === "/" && document.activeElement !== $("q")) { e.preventDefault(); $("q").focus(); } });
