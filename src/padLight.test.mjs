import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

// The conversion is taken from the source itself, with its two type notes removed, so the test runs without a bundler.
const source = readFileSync(new URL("./padLight.ts", import.meta.url), "utf8");
const body = /export function padLightHex\(color: string\): string \| null (\{[\s\S]*?\n\})/.exec(source)[1].replace("(n: number)", "(n)");
const padLightHex = new Function("color", body.slice(1, -1));

test("the pad light takes the automatic accent, which is written as hsl", () => {
  assert.equal(padLightHex("#FFCF12"), "#ffcf12");
  assert.equal(padLightHex("hsl(0 100% 50%)"), "#ff0000");
  assert.equal(padLightHex("hsl(120 100% 50%)"), "#00ff00");
  assert.equal(padLightHex("hsl(240 100% 50%)"), "#0000ff");
  assert.equal(padLightHex("hsl(0 0% 62%)"), "#9e9e9e");
  assert.equal(padLightHex("hsl(400 78% 57%)"), padLightHex("hsl(40 78% 57%)"));
  assert.equal(padLightHex("rgb(1 2 3)"), null);
});