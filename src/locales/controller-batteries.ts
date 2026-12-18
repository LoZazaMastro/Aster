import type { Catalog } from "../i18n";

const entries = [
  ["Controller {number}", "Controller {number}", "Manette {number}", "Controller {number}", "Mando {number}", "Геймпад {number}"],
  ["Controller {number}, {device}", "Controller {number}, {device}", "Manette {number}, {device}", "Controller {number}, {device}", "Mando {number}, {device}", "Геймпад {number}, {device}"],
  ["{controller}: {status}", "{controller}: {status}", "{controller} : {status}", "{controller}: {status}", "{controller}: {status}", "{controller}: {status}"],
  ["Wired power", "Alimentazione via cavo", "Alimentation par câble", "Stromversorgung per Kabel", "Alimentación por cable", "Питание по кабелю"],
  ["No battery", "Senza batteria", "Sans batterie", "Kein Akku", "Sin batería", "Без батареи"],
  ["Battery level unavailable", "Livello della batteria non disponibile", "Niveau de batterie indisponible", "Akkustand nicht verfügbar", "Nivel de batería no disponible", "Уровень заряда недоступен"],
  ["Battery empty", "Batteria scarica", "Batterie vide", "Akku leer", "Batería agotada", "Батарея разряжена"],
  ["Battery low", "Batteria quasi scarica", "Batterie faible", "Akkustand niedrig", "Batería baja", "Низкий заряд батареи"],
  ["Battery medium", "Livello della batteria medio", "Niveau de batterie moyen", "Akkustand mittel", "Nivel de batería medio", "Средний заряд батареи"],
  ["Battery full", "Batteria carica", "Batterie pleine", "Akku voll", "Batería llena", "Батарея заряжена"],
  ["Battery {percent}", "Batteria al {percent}", "Batterie à {percent}", "Akkustand {percent}", "Batería al {percent}", "Заряд батареи {percent}"],
  ["Charging, battery {percent}", "In carica, batteria al {percent}", "En charge, batterie à {percent}", "Lädt, Akkustand {percent}", "Cargando, batería al {percent}", "Заряжается, заряд батареи {percent}"],
  ["Controller battery is low: {name}", "Batteria quasi scarica: {name}", "Batterie de la manette faible : {name}", "Controller-Akku fast leer: {name}", "Batería del mando baja: {name}", "Низкий заряд геймпада: {name}"],
  ["Controller battery is low", "Batteria del controller quasi scarica", "Batterie de la manette presque déchargée", "Controller-Akku fast leer", "La batería del mando está casi agotada", "Аккумулятор геймпада почти разряжен"],
] as const;

export const controllerBatteryStrings: Record<string, Catalog> = Object.fromEntries(
  ["it", "fr", "de", "es", "ru"].map((language, index) => [
    language,
    Object.fromEntries(entries.map(([source, ...translations]) => [source, translations[index]])),
  ]),
);
