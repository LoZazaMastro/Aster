import type { Catalog } from "../i18n";

// Credits (AsterCredits.tsx): the groups and lines added on 17 Dec with the full list of third parties.
const entries = [
  ["Downloadable components", "Componenti scaricabili", "Composants téléchargeables", "Herunterladbare Komponenten", "Componentes descargables", "Загружаемые компоненты"],
  ["Bundled software", "Software distribuito", "Logiciels distribués", "Mitgelieferte Software", "Software distribuido", "Распространяемое ПО"],
  ["Integrations", "Integrazioni", "Intégrations", "Integrationen", "Integraciones", "Интеграции"],
  ["Cemu 2.6, Aster build", "Cemu 2.6, build di Aster", "Cemu 2.6, version d’Aster", "Cemu 2.6, Aster-Build", "Cemu 2.6, compilación de Aster", "Cemu 2.6, сборка Aster"],
] as const;

export const creditsStrings: Record<string, Catalog> = Object.fromEntries(
  ["it", "fr", "de", "es", "ru"].map((language, index) => [
    language,
    Object.fromEntries(entries.map(([source, ...translations]) => [source, translations[index]])),
  ]),
);
