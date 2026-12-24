import { test } from "node:test";
import assert from "node:assert/strict";
import { withDeadline } from "./deadline.ts";

const after = (ms, value) => new Promise((resolve) => setTimeout(() => resolve(value), ms));

test("an answer in time is the answer, and the fallback is never asked", async () => {
  let asked = 0;
  assert.equal(await withDeadline(after(5, "page"), 200, () => { asked++; return "nothing"; }), "page");
  await after(30);
  assert.equal(asked, 0);
});

test("a source that never answers ends with the fallback instead of waiting forever", async () => {
  const started = Date.now();
  assert.equal(await withDeadline(new Promise(() => {}), 20, () => null), null);
  assert.ok(Date.now() - started < 1000);
});

test("a late answer is still there for whoever kept the request", async () => {
  const work = after(40, "late page");
  assert.equal(await withDeadline(work, 5, () => "what was already known"), "what was already known");
  assert.equal(await work, "late page");
});

test("a failure before the deadline is passed on, one after it is not", async () => {
  await assert.rejects(withDeadline(Promise.reject(new Error("offline")), 200, () => null), /offline/);
  const slowFailure = after(30).then(() => { throw new Error("too late"); });
  slowFailure.catch(() => {});
  assert.equal(await withDeadline(slowFailure, 5, () => "kept"), "kept");
  await after(40);
});
