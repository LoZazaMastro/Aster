import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { test } from "node:test";

const source = stripTypeScriptTypes(readFileSync(new URL("./userMusicCore.ts", import.meta.url), "utf8"));
const { classifySession } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);

test("between two tracks the user's music still counts, paused it does not", () => {
  for (const [app, kind] of [["YouTube Music", "youtubeMusic"], ["Spotify Connect", "spotify"]]) {
    assert.equal(classifySession({ app, title: "Song", playing: true }), kind);
    assert.equal(classifySession({ app, title: "Song", playing: false, starting: true }), kind);
    assert.equal(classifySession({ app, title: "Song", playing: false }), null);
  }
});
