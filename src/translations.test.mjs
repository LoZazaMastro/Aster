import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { parseSync } from "vite";

const source = import.meta.dirname;
const languages = ["it", "fr", "de", "es", "ru"];
const invariantKeys = new Map([
  ["5.1", "Standard notation for a six-channel audio configuration."],
  ["7.1", "Standard notation for an eight-channel audio configuration."],
  ["ASUS", "Manufacturer's logo in the startup screen picker."],
  ["Alt", "The Alt keycap in the keyboard hint."],
  ["Amazon Games", "Amazon's launcher brand."],
  ["Aster", "The application's brand."],
  ["Battle.net", "Blizzard's launcher brand."],
  ["BrenticusMaximus · LoZazaMastro", "Two credited contributor handles."],
  ["CPU", "Processor acronym in the system monitor's technical column."],
  ["Discord", "Discord's service and application brand."],
  ["Dreamcast", "Sega's console brand."],
  ["EA app", "Electronic Arts' launcher brand."],
  ["Epic Games", "Epic's launcher brand."],
  ["Famicom Disk System", "Nintendo's Japanese platform name."],
  ["GOG", "CD Projekt's store brand."],
  ["Game Boy · Game Boy Color · Game Boy Advance", "Three Nintendo platform names in the emulator picker."],
  ["Game Boy", "Nintendo's original Game Boy platform name."],
  ["Game Boy Advance", "Nintendo's Game Boy Advance platform name."],
  ["Game Boy Color", "Nintendo's Game Boy Color platform name."],
  ["GameCube", "Nintendo's GameCube platform name."],
  ["GameCube · Wii", "Two Nintendo platform names in the emulator picker."],
  ["ICO", "Image file format abbreviation in the artwork filter."],
  ["JPEG", "Image file format abbreviation in the artwork filter."],
  ["Lenovo", "Manufacturer's logo in the startup screen picker."],
  ["Lossless Scaling", "Lossless Scaling's application brand."],
  ["LoZazaMastro", "A credited contributor handle."],
  ["Master System", "Sega's Master System platform name."],
  ["Mega Drive", "Sega's Mega Drive platform name."],
  ["MSI", "Manufacturer's logo in the startup screen picker."],
  ["Microsoft Store", "Microsoft's store brand."],
  ["NES", "Initialism of Nintendo Entertainment System in the platform list."],
  ["NES · SNES", "Two Nintendo platform initialisms in the emulator picker."],
  ["Nintendo 3DS", "Nintendo's Nintendo 3DS platform name."],
  ["Nintendo 64", "Nintendo's Nintendo 64 platform name."],
  ["Nintendo DS", "Nintendo's Nintendo DS platform name."],
  ["Nintendo Entertainment System", "Nintendo's full NES platform name."],
  ["Nintendo GameCube", "Nintendo's full GameCube platform name."],
  ["Nintendo Switch", "Nintendo's Switch platform name."],
  ["P", "The P keycap in the keyboard hint."],
  ["Paweł Kuna · Kazuhiko Arase", "The credited names of two authors."],
  ["PID", "Process identifier acronym in the system monitor's technical column."],
  ["PNG", "Image file format abbreviation in the artwork filter."],
  ["Playhub", "Product logo in the startup screen picker."],
  ["PlayStation", "Sony's original PlayStation platform name."],
  ["PlayStation 2", "Sony's second PlayStation platform name."],
  ["PlayStation 3", "Sony's third PlayStation platform name."],
  ["PlayStation Portable", "Sony's original portable PlayStation platform name."],
  ["PlayStation Vita", "Sony's PlayStation Vita platform name."],
  ["ROG", "Republic of Gamers logo in the startup screen picker."],
  ["Saturn", "The short form of Sega Saturn in the emulator picker."],
  ["RetroAchievements", "The achievement service's brand, used as a setup step name."],
  ["Sega Saturn", "Sega's Saturn platform name."],
  ["Spotify", "Spotify's service brand."],
  ["Spotify Connect", "Spotify's device handoff product name."],
  ["Steam", "Valve's platform brand."],
  ["Steam Deck", "Valve's handheld logo in the startup screen picker."],
  ["SteamGridDB", "SteamGridDB's artwork service brand."],
  ["SteamGridDB API", "SteamGridDB's API name shown by the provider selector."],
  ["SteamOS", "Valve's operating system logo in the startup screen picker."],
  ["Stremio", "Stremio's service and application brand."],
  ["Super Nintendo", "Nintendo's Super Nintendo platform name."],
  ["Ubisoft Connect", "Ubisoft's launcher brand."],
  ["WebP", "Image file format name in the artwork filter."],
  ["Wii", "Nintendo's Wii platform name."],
  ["Wii U", "Nintendo's Wii U platform name."],
  ["Windows Update", "Microsoft's OS update feature name."],
  ["XBOX", "Microsoft's store brand in Aster's chosen capitalization."],
  ["XBOX 360", "Microsoft's Xbox 360 platform name in Aster's chosen capitalization."],
  ["Microsoft Xbox", "Microsoft's original Xbox console, by its full name."],
  ["Microsoft Xbox 360", "Microsoft's Xbox 360 console, by its full name."],
  ["Nintendo Famicom Disk System", "Nintendo's Japanese platform, by its full name."],
  ["Nintendo Game Boy", "Nintendo's Game Boy, by its full name."],
  ["Nintendo Game Boy Advance", "Nintendo's Game Boy Advance, by its full name."],
  ["Nintendo Game Boy Color", "Nintendo's Game Boy Color, by its full name."],
  ["Nintendo Wii", "Nintendo's Wii, by its full name."],
  ["Nintendo Wii U", "Nintendo's Wii U, by its full name."],
  ["SEGA Dreamcast", "Sega's Dreamcast, by its full name."],
  ["SEGA Master System", "Sega's Master System, by its full name."],
  ["SEGA Mega Drive", "Sega's Mega Drive, by its full name."],
  ["SEGA CD", "Sega's CD add-on, by its product name."],
  ["MS-DOS", "Microsoft operating system name."],
  ["ScummVM", "The ScummVM project name."],
  ["FinalBurn Neo", "The FinalBurn Neo arcade emulator name."],
  ["Arcade (FinalBurn Neo)", "Arcade category with its emulator name."],
  ["SEGA Saturn", "Sega's Saturn, by its full name."],
  ["Sony PlayStation", "Sony's original PlayStation, by its full name."],
  ["Sony PlayStation 2", "Sony's PlayStation 2, by its full name."],
  ["Sony PlayStation 3", "Sony's PlayStation 3, by its full name."],
  ["Sony PlayStation Portable", "Sony's PlayStation Portable, by its full name."],
  ["Sony PlayStation Vita", "Sony's PlayStation Vita, by its full name."],
  ["Super Nintendo Entertainment System", "Nintendo's Super Nintendo, by its full name."],
  ["Xbox", "Microsoft's original Xbox platform name."],
  ["Xbox 360", "Microsoft's Xbox 360 platform name."],
  ["Xbox Game Bar", "Microsoft's Game Bar product name."],
  ["XBOX Game Pass", "Microsoft's subscription brand in Aster's chosen capitalization."],
  ["YouTube Music", "Google's music service brand."],
  ["iiDB", "The artwork and soundbite provider's name."],
  ["itch.io", "The store's brand and domain."],
  ["jarto666 · GPL-3.0-or-later", "A credited contributor handle and an SPDX license identifier."],
  ["zlib · Apache-2.0 · MIT", "Three SPDX license identifiers."],
  ["{name}", "Only the supplied proper name is rendered. The template contains no words."],
]);
const identicalIn = new Map([
  ["Album", { it: "The music catalog uses « Album ».", fr: "The music catalog uses « Album ».",
    de: "German uses « Album », with « Alben » for the plural." }],
  ["App", { it: "The app section uses « App ».", de: "The app section uses « App ».",
    es: "Aster uses « App » for the short UI label, as in « Cerrar app »." }],
  ["Arcade", { it: "The arcade platform keeps its category name.", fr: "The arcade platform keeps its category name.",
    de: "The arcade platform keeps its category name.", es: "The arcade platform keeps its category name.",
    ru: "The arcade platform keeps its category name." }],
  // The catalogs already localize Desktop Mode and Gaming Mode in settings
  // and mode descriptions. Their standalone labels still need entries.
  ["Dimensions", { fr: "The French plural is also « Dimensions »." }],
  ["Home", { it: "The Italian navigation catalog already keeps « Home »." }],
  ["Name", { de: "The German noun is also « Name »." }],
  ["Notes", { fr: "The French plural is also « Notes »." }],
  ["Options", { fr: "The French plural is also « Options »." }],
  ["Playlist", { fr: "French uses « playlist ».", de: "German uses « Playlist »." }],
  ["Screenshots", { de: "The German plural of Screenshot is also « Screenshots »." }],
  ["Source", { fr: "The French noun is also « Source »." }],
  ["Steam Store", { it: "The Italian store label keeps « Store ».", de: "The German store label keeps « Store »." }],
  ["Streaming", { fr: "Common loanword « streaming ».", de: "Common loanword « Streaming ».", es: "Common loanword « streaming »." }],
  ["Surround 5.1", { it: "The surround setting already uses this label.", fr: "The surround setting already uses this label." }],
  ["Surround 7.1", { it: "The surround setting already uses this label.", fr: "The surround setting already uses this label." }],
  ["Video", { it: "The Italian settings catalog already keeps « Video ».", de: "The German noun is also « Video »." }],
  ["Xbox Store", { it: "The Italian store label keeps « Store ».", de: "The German store label keeps « Store »." }],
  ["{h} h {m} min", { it: "The two abbreviated SI units have the same form in Italian." }],
]);
const localTables = [
  // These tables are checked even for rows whose callers obtain the key at runtime.
  ["components/GamingSplash.tsx", "splashText", "indexes", "object", "splashText[name]?.[indexes[language()] ?? -1]"],
  ["components/amdControls.ts", "labels", "languages", "object", "labels[key]?.[languages.indexOf(language())]"],
  ["components/losslessScaling.ts", "labels", "languages", "object"],
  ["components/nvidiaControls.ts", "labels", null, "object-with-english"],
  ["components/SystemMonitor.tsx", "headings", "locales", "map", "headings.get(key)?.[locales.indexOf(language())]"],
  ["locales/cinema.ts", "entries", "indexes", "tuples", "rows.get(key)?.[indexes[language()]]"],
  ["locales/now-playing-stage.ts", "strings", "indexes", "tuples", "labels.get(key)?.[indexes[language()]]"],
];
const anyProperty = Symbol("runtime property");
const mapLookup = Symbol("Map lookup");
const maxAlternatives = 128;
const functionTypes = new Set(["FunctionDeclaration", "FunctionExpression", "ArrowFunctionExpression"]);
const wrappers = new Set(["TSAsExpression", "TSSatisfiesExpression", "TSTypeAssertion",
  "TSNonNullExpression", "ParenthesizedExpression", "ChainExpression", "JSXExpressionContainer"]);

function* sourceFiles(directory) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) yield* sourceFiles(path);
    else if (/\.[cm]?[jt]sx?$/.test(entry.name) && !/\.(?:test|spec|d)\.[^.]+$/.test(entry.name)) yield path;
  }
}

function* children(node) {
  for (const [key, value] of Object.entries(node)) {
    if (key === "typeAnnotation" || key === "typeParameters") continue;
    if (Array.isArray(value)) yield* value.filter((item) => item?.type);
    else if (value?.type) yield value;
  }
}

function unwrap(node) {
  while (wrappers.has(node?.type)) node = node.expression;
  return node;
}

function propertyName(node, computed) {
  if (!computed && node?.type === "Identifier") return node.name;
  if (node?.type === "Literal") return String(node.value);
  return anyProperty;
}

function bind(scope, pattern, binding, selection = []) {
  if (!pattern) return;
  switch (pattern.type) {
    case "Identifier":
      scope.bindings.set(pattern.name, { ...binding, selection });
      return;
    case "AssignmentPattern":
      bind(scope, pattern.left, { ...binding, fallback: pattern.right }, selection);
      return;
    case "ArrayPattern":
      pattern.elements.forEach((element, index) => bind(scope, element, binding, [...selection, String(index)]));
      return;
    case "ObjectPattern":
      for (const property of pattern.properties) {
        if (property.type === "Property") {
          bind(scope, property.value, binding, [...selection, propertyName(property.key, property.computed)]);
        }
      }
  }
}

function parseModule(filename, content) {
  const { program, errors } = parseSync(filename, content);
  assert.deepEqual(errors.filter((error) => error.severity === "Error"), [], filename);
  const scope = { bindings: new Map() };
  const module = { filename, content, scope, scopes: new WeakMap(), parents: new WeakMap(),
    calls: [], openings: [], exports: new Map(), returns: new WeakMap(), assignments: new Map(), identifiers: [] };
  const writes = [];

  function visit(node, current, parent, owner) {
    if (parent) module.parents.set(node, parent);
    if (node.type === "FunctionDeclaration" && node.id) bind(current, node.id, { value: node, module });
    if (functionTypes.has(node.type)) {
      current = { parent: current, bindings: new Map() };
      owner = node;
      node.params.forEach((param, index) => bind(current, param, { module, owner, index }));
    } else if (node.type === "BlockStatement" || node.type === "CatchClause" || node.type === "ForOfStatement") {
      current = { parent: current, bindings: new Map() };
      if (node.type === "CatchClause") bind(current, node.param, { module });
    }
    module.scopes.set(node, current);
    if (node.type === "ImportDeclaration" && node.importKind !== "type") {
      for (const item of node.specifiers) {
        if (item.importKind === "type") continue;
        const name = item.imported?.name ?? item.imported?.value ??
          (item.type === "ImportNamespaceSpecifier" ? "*" : "default");
        bind(current, item.local, { module, specifier: node.source.value, name });
      }
    }
    if (node.type === "VariableDeclaration") {
      for (const declaration of node.declarations) {
        const collection = parent?.type === "ForOfStatement" && parent.left === node ? parent.right : undefined;
        if (collection) bind(current, declaration.id, { value: collection, module }, [anyProperty]);
        else bind(current, declaration.id, { value: declaration.init, module });
      }
    }
    if (node.type === "ExportNamedDeclaration" && !node.source) {
      const declaration = node.declaration;
      if (declaration?.id) module.exports.set(declaration.id.name, declaration.id.name);
      for (const item of declaration?.declarations ?? []) {
        if (item.id.type === "Identifier") module.exports.set(item.id.name, item.id.name);
      }
      for (const item of node.specifiers) module.exports.set(item.exported.name, item.local.name);
    }
    if (node.type === "ReturnStatement" && owner && node.argument) {
      if (!module.returns.has(owner)) module.returns.set(owner, []);
      module.returns.get(owner).push(node.argument);
    }
    if (node.type === "CallExpression") module.calls.push(node);
    if (node.type === "JSXOpeningElement") module.openings.push(node);
    if (node.type === "Identifier") module.identifiers.push(node);
    if (node.type === "AssignmentExpression" && node.operator === "=" && node.left.type === "Identifier") writes.push(node);
    for (const child of children(node)) visit(child, current, node, owner);
  }

  visit(program, scope);
  for (const write of writes) {
    const binding = findBinding(module.scopes.get(write), write.left.name);
    if (!binding) continue;
    if (!module.assignments.has(binding)) module.assignments.set(binding, []);
    module.assignments.get(binding).push(write);
  }
  return module;
}

function findBinding(scope, name) {
  while (scope) {
    if (scope.bindings.has(name)) return scope.bindings.get(name);
    scope = scope.parent;
  }
}

function audit(modules) {
  const byPath = new Map(modules.map((module) => [resolve(module.filename), module]));
  const callsByFunction = new Map();
  const sites = new Map();
  const loading = [];
  const projectTables = validateLocalTables(modules);

  function importedModule(binding) {
    if (!binding.specifier?.startsWith(".")) return;
    const path = resolve(dirname(binding.module.filename), binding.specifier);
    return byPath.get(path) ?? [".ts", ".tsx", ".js", ".jsx", "/index.ts", "/index.tsx"]
      .map((extension) => byPath.get(path + extension)).find(Boolean);
  }

  function resolvedBinding(module, expression, seen = new Set()) {
    const node = unwrap(expression);
    if (!node || seen.has(node)) return;
    seen.add(node);
    if (node.type === "Identifier" || node.type === "JSXIdentifier") {
      const binding = findBinding(module.scopes.get(node), node.name);
      return followBinding(binding, seen);
    }
    if (node.type === "MemberExpression" && node.object.type === "Identifier") {
      const binding = findBinding(module.scopes.get(node.object), node.object.name);
      if (binding?.name === "*") {
        const target = importedModule(binding);
        const name = propertyName(node.property, node.computed);
        return exportedBinding(target, name, seen);
      }
    }
    if (functionTypes.has(node.type)) return { module, value: node };
  }

  function exportedBinding(target, name, seen) {
    if (!target) return;
    return followBinding(target.scope.bindings.get(target.exports.get(name)), seen);
  }

  function followBinding(binding, seen) {
    if (!binding || seen.has(binding)) return;
    seen.add(binding);
    if (binding.specifier) return exportedBinding(importedModule(binding), binding.name, seen);
    if (binding.selection?.length || binding.owner) return;
    if (unwrap(binding.value)?.type === "Identifier") {
      return resolvedBinding(binding.module, binding.value, seen);
    }
    return binding;
  }

  function recordCaller(module, callee, args) {
    const target = resolvedBinding(module, callee);
    if (!functionTypes.has(target?.value?.type)) return;
    if (!callsByFunction.has(target.value)) callsByFunction.set(target.value, []);
    callsByFunction.get(target.value).push({ module, args });
  }

  for (const module of modules) {
    for (const call of module.calls) {
      recordCaller(module, call.callee, call.arguments);
    }
    for (const tag of module.openings) {
      if (!/^[A-Z]/.test(tag.name.name ?? "")) continue;
      const properties = tag.attributes.map((attribute) => attribute.type === "JSXSpreadAttribute"
        ? { type: "SpreadElement", argument: attribute.argument }
        : { type: "Property", key: { type: "Literal", value: attribute.name.name }, value: attribute.value });
      recordCaller(module, tag.name, [{ type: "ObjectExpression", properties }]);
    }
  }

  // Follow values backwards from the translation argument. Selections keep tuple
  // positions and object properties separate, even when the lookup key is dynamic.
  // The audit resolves source literals without executing app modules. Strings
  // supplied only by the OS, IPC, or external services need a separate contract.
  function values(module, expression, selection = [], stack = new Set(), frame = new Map()) {
    const node = unwrap(expression);
    if (!node || stack.has(node) || stack.size >= 30) return [];
    stack.add(node);
    try {
      const get = (child, path = selection) => values(module, child, path, stack, frame);
      if (node.type === "Literal") return !selection.length && typeof node.value === "string" ? [node.value] : [];
      if (node.type === "TemplateLiteral" && !selection.length) {
        let result = [node.quasis[0].value.cooked];
        for (const [index, interpolation] of node.expressions.entries()) {
          const middle = get(interpolation);
          if (result.length * middle.length > maxAlternatives) return [];
          result = result.flatMap((prefix) => middle.map((value) => prefix + value + node.quasis[index + 1].value.cooked));
        }
        return result;
      }
      if (node.type === "ConditionalExpression") return [...get(node.consequent), ...get(node.alternate)];
      if (node.type === "LogicalExpression") {
        return node.operator === "&&" ? get(node.right) : [...get(node.left), ...get(node.right)];
      }
      if (node.type === "MemberExpression") {
        const name = propertyName(node.property, node.computed);
        const binding = node.object.type === "Identifier" && findBinding(module.scopes.get(node.object), node.object.name);
        if (binding?.name === "*") {
          const target = exportedBinding(importedModule(binding), name, new Set());
          return target ? values(target.module, target.value, selection, stack, frame) : [];
        }
        return get(node.object, [name, ...selection]);
      }
      if (node.type === "Identifier") {
        let binding = findBinding(module.scopes.get(node), node.name);
        if (binding?.specifier) binding = exportedBinding(importedModule(binding), binding.name, new Set());
        if (!binding) return [];
        const path = [...(binding.selection ?? []), ...selection];
        const result = values(binding.module, binding.value, path, stack, frame);
        for (const write of binding.module.assignments.get(binding) ?? []) {
          result.push(...values(binding.module, write.right, path, stack, frame));
        }
        if (binding.fallback) result.push(...values(binding.module, binding.fallback, selection, stack, frame));
        if (!binding.owner) return result;
        const call = frame.get(binding.owner);
        const callers = call ? [call] : callsByFunction.get(binding.owner) ?? [];
        for (const caller of callers) {
          result.push(...values(caller.module, caller.args[binding.index], path, stack, frame));
        }
        // A callback invoked by an array method receives elements of its source array.
        const callback = binding.module.parents.get(binding.owner);
        const method = binding.index === 0 && callback?.type === "CallExpression" &&
          callback.arguments[0] === binding.owner && callback.callee.type === "MemberExpression" && callback.callee;
        if (method && ["map", "flatMap", "forEach", "filter", "find", "some", "every"].includes(method.property.name)) {
          result.push(...values(binding.module, method.object, [anyProperty, ...path], stack, frame));
        }
        return [...new Set(result)];
      }
      const [key, ...rest] = selection;
      if (key?.kind === mapLookup && node.type === "NewExpression" && node.callee.name === "Map") {
        const rows = unwrap(node.arguments[0]);
        if (rows?.type !== "ArrayExpression" || key.name === anyProperty) {
          return get(rows, [anyProperty, "1", ...rest]);
        }
        return rows.elements.flatMap((row) => {
          const pair = unwrap(row);
          if (pair?.type !== "ArrayExpression") return get(pair, ["1", ...rest]);
          const name = propertyName(pair.elements[0], true);
          return name === key.name || name === anyProperty ? get(pair.elements[1], rest) : [];
        });
      }
      if (node.type === "ArrayExpression" && selection.length) {
        if (key === anyProperty) return node.elements.flatMap((item) => get(item, rest));
        if (/^\d+$/.test(key)) return get(node.elements[Number(key)], rest);
      }
      if (node.type === "ObjectExpression" && selection.length) {
        const result = [];
        for (const property of [...node.properties].reverse()) {
          if (property.type === "SpreadElement") result.push(...get(property.argument, selection));
          else if (key === anyProperty || key === propertyName(property.key, property.computed)) {
            result.push(...get(property.value, rest));
            if (key !== anyProperty) break;
          }
        }
        return result;
      }
      if (node.type === "CallExpression") {
        const method = unwrap(node.callee);
        if (method?.type === "Identifier" && method.name === "String" &&
            !findBinding(module.scopes.get(method), "String")) return get(node.arguments[0]);
        if (method?.type === "MemberExpression" && !method.computed) {
          if (method.property.name === "get") {
            return get(method.object, [{ kind: mapLookup, name: propertyName(node.arguments[0], true) }, ...selection]);
          }
          if (method.property.name === "find") return get(method.object, [anyProperty, ...selection]);
          if (method.property.name === "at") {
            const index = propertyName(node.arguments[0], true);
            return get(method.object, [index, ...selection]);
          }
          if (method.property.name === "filter") return get(method.object);
          if (method.property.name === "map" && selection.length) {
            const mapper = resolvedBinding(module, node.arguments[0]);
            if (functionTypes.has(mapper?.value?.type)) {
              const results = mapper.value.body.type === "BlockStatement"
                ? mapper.module.returns.get(mapper.value) ?? [] : [mapper.value.body];
              return results.flatMap((result) => values(mapper.module, result, rest, stack, frame));
            }
          }
        }
        const target = resolvedBinding(module, node.callee);
        if (!functionTypes.has(target?.value?.type) || translationArgument(target) !== undefined) return [];
        const nextFrame = new Map(frame).set(target.value, { module, args: node.arguments });
        const results = target.value.body.type === "BlockStatement"
          ? target.module.returns.get(target.value) ?? [] : [target.value.body];
        return results.flatMap((result) => values(target.module, result, selection, stack, nextFrame));
      }
      if (node.type === "BinaryExpression" && node.operator === "+" && !selection.length) {
        const left = get(node.left);
        const right = get(node.right);
        if (left.length * right.length <= maxAlternatives) return left.flatMap((prefix) => right.map((suffix) => prefix + suffix));
      }
      return [];
    } finally {
      stack.delete(node);
    }
  }

  function translationArgument(target) {
    if (!target || relative(source, target.module.filename) !== "i18n.ts") return;
    if (target.value?.id?.name === "t") return 0;
    if (target.value?.id?.name === "tIn") return 1;
  }

  function location(module, call) {
    return `${relative(source, module.filename).replaceAll("\\", "/")}:${module.content.slice(0, call.start).split("\n").length}`;
  }

  function accessibleOnly(module, node, followingAlias = false) {
    for (let parent = module.parents.get(node); parent; parent = module.parents.get(parent)) {
      if (parent.type === "JSXAttribute") {
        if (parent.name.name === "aria-label") return true;
        const tag = module.parents.get(parent)?.name;
        const binding = findBinding(module.scopes.get(tag), tag?.name);
        // AsterLoader documents `label` as its accessible name; only `caption` is rendered.
        return parent.name.name === "label" && binding?.name === "AsterLoader" &&
          importedModule(binding)?.filename === resolve(source, "components/AsterLoader.tsx");
      }
      if (parent.type === "Property") return propertyName(parent.key, parent.computed) === "aria-label";
      if (!followingAlias && parent.type === "VariableDeclarator" && parent.id.type === "Identifier") {
        const binding = findBinding(module.scopes.get(parent), parent.id.name);
        const reads = module.identifiers.filter((id) => {
          if (id === parent.id || id.name !== parent.id.name || findBinding(module.scopes.get(id), id.name) !== binding) return false;
          const use = module.parents.get(id);
          return !(use?.type === "MemberExpression" && use.property === id && !use.computed) &&
            !(use?.type === "Property" && use.key === id && !use.computed);
        });
        return reads.length > 0 && reads.every((id) => accessibleOnly(module, id, true));
      }
      if (functionTypes.has(parent.type) || parent.type === "JSXElement") return false;
    }
    return false;
  }

  function translationKeys(module, call, argumentIndex) {
    const argument = unwrap(call.arguments[argumentIndex]);
    const branch = module.parents.get(call);
    // In `id === sentinel ? t("…") : t(displayName ?? id)`, the last id
    // cannot be the sentinel. This occurs in the emulation import groups.
    const condition = branch?.type === "ConditionalExpression" && unwrap(branch.test);
    if (branch?.alternate === call && condition?.type === "BinaryExpression" && condition.operator === "===" &&
        argument?.type === "LogicalExpression" && argument.operator === "??") {
      const fallback = unwrap(argument.right);
      const { left, right } = condition;
      const excluded = fallback?.type === "Identifier" &&
        (left.type === "Identifier" && left.name === fallback.name ? right
          : right.type === "Identifier" && right.name === fallback.name ? left : null);
      if (excluded) {
        const blocked = new Set(values(module, excluded));
        if (blocked.size === 1) {
          return [...values(module, argument.left), ...values(module, fallback).filter((key) => !blocked.has(key))];
        }
      }
    }
    return values(module, argument);
  }

  for (const module of modules) {
    for (const call of module.calls) {
      const argument = translationArgument(resolvedBinding(module, call.callee));
      if (argument === undefined) continue;
      for (const key of new Set(translationKeys(module, call, argument))) {
        if (!key.trim()) continue;
        const site = location(module, call);
        if (key === "Loading…" && !accessibleOnly(module, call)) loading.push(site);
        const table = projectTables.byModule.get(module);
        const parent = module.parents.get(call);
        if (table?.fallback && parent?.type === "LogicalExpression" && parent.right === call &&
            module.content.slice(parent.left.start, parent.left.end) === table.fallback && table.keys.has(key)) continue;
        if (!sites.has(key)) sites.set(key, new Set());
        sites.get(key).add(site);
      }
    }
  }
  return { sites, loading, projectTables };
}

function validateLocalTables(modules) {
  const byModule = new Map();
  const errors = [];
  let count = 0;
  for (const [filename, name, localeName, format, fallback] of localTables) {
    const module = modules.find((item) => item.filename === resolve(source, filename));
    if (!module) continue; // Unit fixtures have no application tables.
    const table = unwrap(module.scope.bindings.get(name)?.value);
    const localeOrder = unwrap(module.scope.bindings.get(localeName)?.value);
    const offset = format === "object-with-english" || format === "tuples" ? 1 : 0;
    if (localeOrder?.type === "ObjectExpression") {
      assert.deepEqual(languages.map((id) => localeOrder.properties.find(({ key }) =>
        propertyName(key, false) === id)?.value.value), languages.map((_, index) => index + offset), filename);
    } else if (localeOrder?.type === "ArrayExpression") {
      assert.deepEqual(localeOrder.elements.map((item) => item.value), languages, filename);
    } else if (localeName === null) {
      assert.match(module.content, /\["en",\s*"it",\s*"fr",\s*"de",\s*"es",\s*"ru"\]\.indexOf\(language\(\)\)/, filename);
    } else {
      assert.fail(`${filename}: unrecognized language order for ${name}`);
    }

    let rows;
    if (format.startsWith("object") && table?.type === "ObjectExpression") {
      rows = table.properties.map((property) => [propertyName(property.key, property.computed), property.value]);
    } else if (format === "map" && table?.type === "NewExpression" && table.callee.name === "Map") {
      rows = table.arguments[0].elements.map((row) => [row.elements[0].value, row.elements[1]]);
    } else if (format === "tuples" && table?.type === "ArrayExpression") {
      rows = table.elements.map((row) => [row.elements[0].value, row]);
    } else {
      assert.fail(`${filename}: unrecognized local translation table ${name}`);
    }
    const keys = new Set();
    count += rows.length;
    for (const [key, row] of rows) {
      const entries = unwrap(row)?.elements ?? [];
      const missing = languages.filter((_, index) => {
        const value = unwrap(entries[index + offset])?.value;
        return typeof value !== "string" || !value.trim();
      });
      if (typeof key !== "string" || keys.has(key) || missing.length || entries.length !== languages.length + offset) {
        errors.push(`${filename} ${name}[${String(key)}] — ${missing.length ? missing.join(", ") : "invalid row or duplicate key"}`);
      } else {
        keys.add(key);
      }
    }
    byModule.set(module, { fallback, keys });
  }
  return { byModule, count, errors };
}

async function catalogs() {
  const path = join(source, "i18n.ts");
  const text = readFileSync(path, "utf8");
  const { program } = parseSync(path, text);
  const imports = new Map();
  for (const declaration of program.body.filter((node) => node.type === "ImportDeclaration")) {
    const locale = await import(new URL(`${declaration.source.value}.ts`, pathToFileURL(path)));
    for (const item of declaration.specifiers) imports.set(item.local.name, locale[item.imported.name]);
  }
  // Use the real fallback chain. Comparing tIn() against its key would miss
  // legitimate identical translations and would hide a missing catalog entry.
  const chains = ["t", "tIn"].map((name) => {
    const fn = program.body.find((node) => node.declaration?.id?.name === name).declaration;
    const entry = fn.body.body.find((node) => node.declarations?.[0]?.id?.name === "entry");
    const lookup = text.slice(entry.start, entry.end);
    const layers = [...lookup.matchAll(/(\w+)\[(?:id|lang)\]\?\.\[text\]/g)].map((match) => match[1]);
    if (lookup.includes("catalog[text]")) layers.push("CATALOGS");
    assert.ok(layers.length && layers.at(-1) === "CATALOGS", `Unrecognized lookup in ${name}()`);
    return layers;
  });
  assert.deepEqual(chains[0], chains[1], "t() and tIn() must use the same catalogs");
  return new Map(languages.map((id) => [id, chains[0].map((name) => {
    const catalog = name === "CATALOGS" ? imports.get(id) : imports.get(name)?.[id];
    assert.ok(catalog, `Missing ${id} catalog for ${name}`);
    return catalog;
  })]));
}

test("resolves literal translations in tables, aliases and function arguments", () => {
  const fixture = (name, code) => parseModule(resolve(source, name), code);
  const i18n = fixture("i18n.ts", `
    export function t(text) {}
    export function tIn(locale, text) {}
    export function errorText(error) { return t(String(error)) }
  `);
  const table = fixture("fixture-table.ts", `export const help = {
    first: ["icon", "First help phrase"],
    second: ["bell", "Second help phrase"],
  }`);
  const screen = fixture("fixture-screen.tsx", `
    import { t as translate, tIn, errorText } from "./i18n";
    import { help } from "./fixture-table";
    const alias = translate;
    function hint(value) { return alias(value) }
    const row = help[key];
    const [, label] = row;
    hint(label);
    const items = [{ title: "Mapped phrase" }];
    items.map(({ title }) => translate(title));
    const records = ["Found phrase"].map(value => ({ value }));
    translate(records.find(selected)?.value ?? "Search fallback");
    const phrases = new Map([["id", "Map phrase"]]);
    translate(phrases.get("id"));
    let updated = "Before assignment";
    if (button) updated = "After assignment";
    translate(updated);
    for (const { title } of [{ title: "Iterated phrase" }]) hint(title);
    function Item({ title }) { return <span>{translate(title)}</span> }
    <Item title="Prop phrase" />;
    const sentinel = "internal id";
    function title(id) {
      return id === sentinel ? translate("No platform") : translate(labels.get(id)?.name ?? id);
    }
    title(sentinel);
    title("Visible id");
    errorText("Fixed error text");
    tIn("it", choice ? "Other phrase" : "Another phrase");
    <span aria-label={translate("Loading…")}>{translate("Loading…")}</span>;
    const accessibleName = translate("Loading…");
    <span aria-label={accessibleName} />;
    const visibleName = translate("Loading…");
    <span title={visibleName}>{visibleName}</span>;
    function scoped(translate) { return translate("Unrelated function"); }
  `);
  const { sites, loading } = audit([i18n, table, screen]);
  assert.deepEqual([...sites.keys()].sort(), [
    "After assignment", "Another phrase", "Before assignment", "First help phrase",
    "Fixed error text", "Found phrase", "Iterated phrase", "Loading…", "Map phrase", "Mapped phrase",
    "No platform", "Other phrase", "Prop phrase", "Search fallback", "Second help phrase", "Visible id",
  ]);
  assert.equal(loading.length, 2);
});

const parsed = [...sourceFiles(source)].map((path) => parseModule(path, readFileSync(path, "utf8")));
const result = audit(parsed);

test("Loading… is used only as an accessible label", () => {
  assert.deepEqual(result.loading, [], "Use AsterLoader for visual feedback");
});

test(`all ${result.projectTables.count} entries in component catalogs have five translations`, () => {
  assert.deepEqual(result.projectTables.errors, []);
});

test("every translation key is present in all five localized catalogs", async (context) => {
  const allCatalogs = await catalogs();
  const missing = [];
  for (const [key, sites] of result.sites) {
    if (invariantKeys.has(key)) continue;
    const absent = languages.filter((id) => {
      if (Object.hasOwn(identicalIn.get(key) ?? {}, id)) return false;
      const entry = allCatalogs.get(id).find((catalog) => Object.hasOwn(catalog, key))?.[key];
      return !(typeof entry === "string" ? entry.trim() : entry?.other?.trim());
    });
    if (absent.length) missing.push(`${JSON.stringify(key)} — ${absent.join(", ")} — ${[...sites].join(", ")}`);
  }
  context.diagnostic(`${result.sites.size} distinct translation keys checked`);
  assert.equal(missing.length, 0,
    `${missing.length} of ${result.sites.size} translation keys missing from at least one catalog:\n${missing.sort().join("\n")}`);
});
