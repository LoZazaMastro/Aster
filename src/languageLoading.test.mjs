import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

const folder = new URL("./locales/translations/", import.meta.url);
const listed = readFileSync(new URL("languages.ts", folder), "utf8");
const ids = [...listed.matchAll(/"id": "([^"]+)"/g)].map((match) => match[1]);
const files = readdirSync(folder).filter((name) => name.endsWith(".json")).map((name) => name.slice(0, -5));
const placeholders = (text) => [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();

test("only complete languages are listed, each with its own strings file", () => {
  assert.deepEqual([...ids].sort(), [...files].sort());
  for (const id of ids) assert.match(listed, new RegExp(`"id": "${id}",\\s*"label": "[^"]+",\\s*"locale": "[^"]+",\\s*"steam": "[^"]+"`));
});

test("every translation keeps the placeholders of its English text and has an 'other' form", () => {
  for (const id of files) {
    const catalog = JSON.parse(readFileSync(new URL(`${id}.json`, folder), "utf8"));
    for (const [key, value] of Object.entries(catalog)) {
      const forms = typeof value === "string" ? [value] : Object.values(value);
      if (typeof value !== "string") assert.equal(typeof value.other, "string", `${id}: «${key}» needs 'other'`);
      // Plural forms may leave out the count where the language says «one» with a word.
      for (const form of forms) {
        for (const name of placeholders(form)) assert.ok(placeholders(key).includes(name), `${id}: «${key}» has an unknown {${name}}`);
        if (typeof value === "string") assert.deepEqual(placeholders(form), placeholders(key), `${id}: «${key}»`);
      }
    }
  }
});

test("the system language picks the regional variant Aster offers", () => {
  const source = readFileSync(new URL("./i18n.ts", import.meta.url), "utf8");
  const body = stripTypeScriptTypes(source.slice(source.indexOf("export function systemLanguageId"), source.indexOf("/** Resolves")).replace(/^export /, ""));
  const pick = (available, tag) => runInNewContext(`${body}\nsystemLanguageId(${JSON.stringify(tag)})`, { AVAILABLE: new Set(available) });
  const all = ["en", "it", "es", "es-419", "pt-PT", "pt-BR", "zh-CN", "nb", "cs"];
  assert.equal(pick(all, "es-MX"), "es-419");
  assert.equal(pick(all, "es-ES"), "es");
  assert.equal(pick(["en", "es"], "es-AR"), "es");
  assert.equal(pick(all, "pt-BR"), "pt-BR");
  assert.equal(pick(all, "pt-AO"), "pt-PT");
  assert.equal(pick(["en", "pt-BR"], "pt-PT"), "pt-BR");
  assert.equal(pick(all, "zh-CN"), "zh-CN");
  assert.equal(pick(all, "zh-TW"), "en");
  assert.equal(pick(all, "no-NO"), "nb");
  assert.equal(pick(all, "cs-CZ"), "cs");
  assert.equal(pick(["en"], "cs-CZ"), "en");
  assert.equal(pick(all, "it"), "it");
});
