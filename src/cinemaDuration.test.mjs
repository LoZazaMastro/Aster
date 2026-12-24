import { test } from "node:test";
import assert from "node:assert/strict";
import { runtimeSeconds, conversionEnd, directDuration, directSeekable } from "./cinemaDuration.ts";

test("direct streams prefer media duration, use a positive catalogue estimate only for display", () => {
  for (const end of [Infinity, NaN, 0, undefined]) {
    assert.equal(directDuration(end, 3000), 3000);
    for (const bad of [Infinity, NaN, 0, -1, undefined]) assert.equal(directDuration(end, bad), undefined);
  }
  assert.equal(directDuration(3120.5, 3000), 3120.5);
});

test("a duration hint cannot authorize a seek outside the stream's available ranges", () => {
  const media = (duration, ranges) => ({ duration, seekable: {
    length: ranges.length, start: i => ranges[i][0], end: i => ranges[i][1],
  } });
  assert.equal(directSeekable(media(Infinity, []), 42), false);
  const stream = media(Infinity, [[10, 50], [120, 3100]]);
  for (const time of [0, 60, 3200]) assert.equal(directSeekable(stream, time), false);
  for (const time of [10, 50, 124, 3020]) assert.equal(directSeekable(stream, time), true);
  assert.equal(directSeekable(media(3120, []), 42), true);
});

test("runtime comes from an individual movie or episode in minutes", () => {
  assert.equal(runtimeSeconds("50 min"), 3000);
  assert.equal(runtimeSeconds("1h 12 min."), 4320);
  assert.equal(runtimeSeconds(49.5), 2970);
  for (const bad of [0, -1, 1500, "50", "50 min / episode", undefined]) assert.equal(runtimeSeconds(bad), undefined);
});

test("4:26 converted out of 50:00 is a partial segment, even on a retry", () => {
  assert.equal(conversionEnd(266, 3000, undefined), "partial");
  assert.equal(conversionEnd(266, undefined, 3000), "partial");
  assert.equal(conversionEnd(266.4, 3000, undefined, 266), "stalled");
  assert.equal(conversionEnd(420, 3000, undefined, 266), "partial");
  assert.equal(conversionEnd(3000, 3000, 4500), "complete");
  assert.equal(conversionEnd(2940, undefined, 3000), "complete");
  assert.equal(conversionEnd(259, undefined, undefined), "complete");
});
