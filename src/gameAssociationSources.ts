import { api } from "./api";
import { searchGameAssociations, type AssociationSource, type GameAssociation } from "./asterApi";
import { locale } from "./i18n";

export type AssociationCandidate = { association: GameAssociation; covers: string[]; fields: number };

function fieldCount(details: object) {
  return Object.values(details).filter((value) =>
    Array.isArray(value) ? value.length > 0 : value !== undefined && value !== null && value !== "",
  ).length;
}

export async function searchAssociationOptions(source: AssociationSource, term: string): Promise<AssociationCandidate[]> {
  if (source === "steam") return (await searchGameAssociations(term)).map((association) => {
    const base = "https://cdn.cloudflare.steamstatic.com/steam/apps/" + association.id;
    return {
      association: { ...association, source }, fields: association.year ? 1 : 0,
      covers: [base + "/library_600x900.jpg", base + "/header.jpg"],
    };
  });
  if (source === "xbox") return (await api.xboxStoreSearch(term, locale().toLowerCase())).map(({ game }) => ({
    association: { source, id: 0, key: game.id.replace(/^msstore:/, ""), title: game.name },
    covers: game.art.cover,
    fields: fieldCount({ hero: game.art.hero, logo: game.art.logo, icon: game.art.icon }),
  }));
  if (source === "playstation") return (await api.playstationMetadataSearch(term, locale())).map((hit) => ({
    association: { source, id: 0, key: hit.id, title: hit.title, year: hit.year ?? null },
    covers: hit.cover ? [hit.cover] : [], fields: fieldCount(hit.details),
  }));
  if (source === "ign") return (await api.ignMetadataSearch(term)).map((hit) => ({
    association: { source, id: 0, key: hit.slug, title: hit.title, year: hit.year ?? null },
    covers: hit.cover ? [hit.cover] : [], fields: fieldCount(hit.details),
  }));
  return (await api.metadataSourceSearch(source, term, locale())).map((hit) => ({
    association: { source, id: 0, key: hit.key, title: hit.title, year: hit.year ?? null },
    covers: hit.cover ? [hit.cover] : [], fields: fieldCount(hit.details),
  }));
}
