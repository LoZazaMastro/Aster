import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import test from "node:test";
import { parseSync } from "vite";

const source = import.meta.dirname;
const dismissLabel = /^(?:(?:close|dismiss)(?: (?:dialog|menu|panel|overlay|preview|view))?|(?:go )?back(?: to (?:home|settings|library|the previous (?:screen|page)))?|chiudi|indietro|fermer|retour|schließen|zurück|cerrar|atrás|закрыть|назад)$/iu;
const dismissHandler = /\b(?:onClose|onBack|onDismiss|close|dismiss|back|closeDialog|closePanel|closePreview|goBack)\b/i;
const closeMark = /^(?:x|×|✕|✖|close|x-mark)$/iu;

function labels(node) {
  if (!node) return [];
  if (node.type === "JSXExpressionContainer") return labels(node.expression);
  if (node.type === "CallExpression" && node.callee.name === "t") return labels(node.arguments[0]);
  if (node.type === "ConditionalExpression") return [...labels(node.consequent), ...labels(node.alternate)];
  if (typeof node.value === "string") return [node.value.trim()];
  return [];
}

function jsxName(node) {
  return node?.name ?? node?.property?.name;
}

function isDismissControl(node, content) {
  const opening = node.type === "JSXElement" ? node.openingElement : node;
  const attributes = new Map(opening.attributes.filter((attr) => attr.type === "JSXAttribute")
    .map(({ name, value }) => [name.name, value]));
  const hasClick = attributes.has("onClick");
  const button = /(?:button|setupaction)$/i.test(jsxName(opening.name)) || labels(attributes.get("role")).includes("button");
  if (!button && !hasClick) return false;
  const visibleLabels = [...(node.children ?? []), ...["aria-label", "ariaLabel", "label", "title", "data-dc-hint"].map((key) => attributes.get(key))];
  if (visibleLabels.flatMap(labels).some((label) => dismissLabel.test(label))) return true;

  const handler = attributes.get("onClick")?.expression;
  if (!handler || !dismissHandler.test(content.slice(handler.start, handler.end))) return false;
  return (node.children ?? []).some((child) => {
    if (labels(child).some((label) => closeMark.test(label))) return true;
    const icon = child.openingElement ?? child;
    return jsxName(icon.name) === "CancelIcon" || icon.attributes?.some((attr) =>
      attr.name?.name === "name" && labels(attr.value).some((label) => closeMark.test(label)));
  });
}

function findDismissControls(filename, content) {
  const { program, errors } = parseSync(filename, content);
  assert.deepEqual(errors.filter((error) => error.severity === "Error"), [], filename);
  const matches = [];
  const visit = (node) => {
    if (!node || typeof node !== "object") return;
    if (["JSXElement", "JSXSelfClosingElement"].includes(node.type) && isDismissControl(node, content)) {
      matches.push(node.start);
    }
    if (node.type === "CallExpression" && node.callee.name === "button" && node.arguments.length >= 3 &&
        labels(node.arguments[1]).some((label) => dismissLabel.test(label))) {
      matches.push(node.start);
    }
    if (node.type === "ObjectExpression") {
      const props = new Map(node.properties.filter((prop) => prop.type === "Property")
        .map(({ key, value }) => [key.name ?? key.value, value]));
      const action = props.get("run");
      if (action && labels(props.get("label")).some((label) => dismissLabel.test(label))) {
        // This action closes the selected external OS window.
        const closesSelectedWindow = filename === "components/WindowDashboard.tsx" &&
          content.slice(action.start, action.end) === "() => close(current)";
        if (!closesSelectedWindow) matches.push(node.start);
      }
    }
    Object.values(node).forEach((child) => Array.isArray(child) ? child.forEach(visit) : visit(child));
  };
  visit(program);
  return matches.map((offset) => `${filename}:${content.slice(0, offset).split("\n").length}`);
}

test("detects visible close and back controls while allowing hints and specific actions", () => {
  const sample = `const view = <>
    <button aria-label={t("Close")} onClick={onClose}>×</button>
    <SetupAction onClick={onBack}>{t("Back")}</SetupAction>
    <button onClick={close}><CancelIcon /></button>
    <button aria-label={t("End process")} onClick={end}>×</button>
    <button aria-label={t("Parent folder")} onClick={back}>↑</button>
    <span aria-hidden="true"><Icon name="chevron-left" /></span>
    <HintBar hints={[["b", "Close"]]} />
  </>;
  const rows = [{ id: "back", label: t("Back"), run: goBack }];
  const fromFactory = button("back", "Back", goBack);`;
  assert.deepEqual(findDismissControls("sample.tsx", sample), ["sample.tsx:2", "sample.tsx:3", "sample.tsx:4", "sample.tsx:10", "sample.tsx:11"]);
});

test("Aster has no drawn control to dismiss a view or return to the previous view", () => {
  const files = readdirSync(source, { recursive: true, withFileTypes: true })
    .filter((file) => file.isFile() && file.name.endsWith(".tsx"));
  const violations = files.flatMap((file) => {
    const filename = join(file.parentPath, file.name);
    return findDismissControls(relative(source, filename).replaceAll("\\", "/"), readFileSync(filename, "utf8"));
  });
  assert.deepEqual(violations, []);
});
