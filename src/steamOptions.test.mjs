import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../src-tauri/src/steam_options.js", import.meta.url), "utf8");

// The parts of a page the script asks for, over a plain tree in document order.
function element(tag, props = {}, children = []) {
  const node = { tag, parentElement: null, children, disabled: false, pressed: 0, click() { node.pressed++; }, ...props };
  if (props.onClick) node["__reactProps$x"] = { onClick: props.onClick };
  children.forEach((child) => { child.parentElement = node; });
  const all = () => children.flatMap((child) => [child, ...child.all()]);
  node.all = all;
  Object.defineProperty(node, "textContent", { get: () => (props.text ?? "") + children.map((child) => child.textContent).join("") });
  node.querySelectorAll = (selector) => all().filter((item) => selector === "*" ? true
    : selector.startsWith("input") ? item.tag === "input" && item.name === "LaunchOption"
      : selector.split(", ").includes(item.tag));
  return node;
}

/** Steam's window as its own code builds it: the ways, «remember», a line of help, then Play and Cancel. */
function steamWindow({ title = "Batman: Arkham City GOTY", names = ["Play Batman", "Configure PC Options"], chosen = 0 } = {}) {
  const press = () => {};
  const ways = names.map((name, index) => element("div", { onClick: press }, [
    element("input", { name: "LaunchOption", id: String(index), checked: index === chosen }),
    element("label", { htmlFor: String(index), text: name }),
  ]));
  const play = element("div", { onClick: press, text: "Play" });
  const cancel = element("div", { onClick: press, text: "Cancel" });
  const body = element("body", {}, [
    element("div", { text: title }), element("div", {}, ways),
    element("div", {}, [element("div", { onClick: press, text: "Always use this option" })]),
    element("div", { text: "This can be changed in Properties" }), element("div", {}, [play, cancel]),
  ]);
  const order = body.all();
  order.forEach((item, index) => { item.compareDocumentPosition = (other) => order.indexOf(other) > index ? 4 : 2; });
  const page = { title, body, querySelectorAll: body.querySelectorAll };
  return { page, play, cancel, inputs: order.filter((item) => item.tag === "input") };
}

function run(pages, request) {
  const popups = new Map(pages.map((page, index) => [index, { m_popup: { document: page } }]));
  const answer = runInNewContext(`(${source})(request)`, {
    request: { appid: 200260, press: null, expected: null, ...request },
    appStore: { GetAppOverviewByAppID: (id) => id === 200260 ? { display_name: "Batman: Arkham City GOTY" } : undefined },
    g_PopupManager: { m_mapPopups: popups },
  });
  return JSON.parse(JSON.stringify(answer));
}

test("the ways to start are read with Play and Cancel, and nothing else that can be pressed", () => {
  const { page } = steamWindow();
  const read = run([steamWindow({ title: "Steam" }).page, page]);
  assert.equal(read.status, "read");
  assert.deepEqual(read.controls.map(({ name, kind, selected }) => [name, kind, selected]), [
    ["Play Batman", "radio", true], ["Configure PC Options", "radio", false], ["Play", "button", null], ["Cancel", "button", null],
  ]);
});

test("the window of another game, none or two of them are not answered", () => {
  assert.equal(run([steamWindow({ title: "Another game" }).page]).status, "missing");
  assert.equal(run([]).status, "missing");
  assert.equal(run([steamWindow().page, steamWindow().page]).status, "unsupported");
  assert.equal(run([steamWindow().page], { appid: 7 }).status, "unsupported");
});

test("a choice is pressed only while the window says what the player was shown", () => {
  const shown = steamWindow();
  const { controls } = run([shown.page]);
  assert.equal(run([shown.page], { press: 1, expected: controls }).status, "pressed");
  assert.equal(shown.inputs[1].pressed, 1);
  assert.equal(run([shown.page], { press: 2, expected: controls }).status, "pressed");
  assert.equal(shown.play.pressed, 1);
  assert.equal(shown.cancel.pressed, 0);
  const moved = steamWindow({ chosen: 1 });
  assert.equal(run([moved.page], { press: 2, expected: controls }).status, "changed");
  assert.equal(moved.play.pressed, 0);
});
