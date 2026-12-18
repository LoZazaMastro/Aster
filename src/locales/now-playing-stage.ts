import { language, t } from "../i18n";

const strings: [string, string, string, string, string, string][] = [
  ["Visualizer options", "Impostazioni visualizzatore", "Paramètres du visualiseur", "Visualisierungseinstellungen", "Ajustes del visualizador", "Настройки визуализатора"],
  ["Now playing", "In riproduzione", "Lecture en cours", "Aktuelle Wiedergabe", "En reproducción", "Сейчас играет"],
  ["Player options", "Opzioni del lettore", "Options du lecteur", "Player-Optionen", "Opciones del reproductor", "Настройки проигрывателя"],
  ["Visualizer effect", "Effetto visivo", "Effet visuel", "Visueller Effekt", "Efecto visual", "Визуальный эффект"],
  ["Layout", "Disposizione", "Disposition", "Layout", "Diseño", "Компоновка"],
  ["Change layout", "Cambia disposizione", "Changer la disposition", "Layout wechseln", "Cambiar diseño", "Сменить компоновку"],
  ["Change effect", "Cambia effetto", "Changer d’effet", "Effekt wechseln", "Cambiar efecto", "Сменить эффект"],
  ["Change track", "Cambia brano", "Changer de titre", "Titel wechseln", "Cambiar de pista", "Сменить трек"],
  ["Rotate camera", "Ruota visuale", "Tourner la caméra", "Kamera drehen", "Girar la cámara", "Повернуть камеру"],
  ["Cover size", "Dimensione copertina", "Taille de la pochette", "Covergröße", "Tamaño de portada", "Размер обложки"],
  ["Full layout", "Completa", "Complète", "Vollständig", "Completo", "Полная"],
  ["Hide clock", "Senza orologio", "Sans horloge", "Ohne Uhr", "Sin reloj", "Без часов"],
  ["Clock only", "Solo orologio", "Horloge seule", "Nur Uhr", "Solo reloj", "Только часы"],
  ["Effect only", "Solo effetto", "Effet seul", "Nur Effekt", "Solo efecto", "Только эффект"],
  ["Large", "Grande", "Grande", "Groß", "Grande", "Большая"],
  ["Small", "Piccola", "Petite", "Klein", "Pequeña", "Маленькая"],
  ["Hidden", "Nascosta", "Masquée", "Ausgeblendet", "Oculta", "Скрыта"],
  ["Track title", "Titolo del brano", "Titre du morceau", "Titel des Stücks", "Título de la pista", "Название трека"],
  ["Artist", "Artista", "Artiste", "Interpret", "Artista", "Исполнитель"],
  ["Playback controls", "Comandi di riproduzione", "Commandes de lecture", "Wiedergabesteuerung", "Controles de reproducción", "Управление воспроизведением"],
  ["Clock", "Orologio", "Horloge", "Uhr", "Reloj", "Часы"],
  ["Particle field", "Campo di particelle", "Champ de particules", "Partikelfeld", "Campo de partículas", "Поле частиц"],
  ["Particle tunnel", "Tunnel di particelle", "Tunnel de particules", "Partikeltunnel", "Túnel de partículas", "Туннель из частиц"],
  ["Particle sphere", "Sfera di particelle", "Sphère de particules", "Partikelkugel", "Esfera de partículas", "Сфера из частиц"],
  ["Particle wave", "Onda di particelle", "Vague de particules", "Partikelwelle", "Onda de partículas", "Волна из частиц"],
  ["Particle ring", "Anello di particelle", "Anneau de particules", "Partikelring", "Anillo de partículas", "Кольцо из частиц"],
  ["Particle knot", "Nodo di particelle", "Nœud de particules", "Partikelknoten", "Nudo de partículas", "Узел из частиц"],
  ["Particle cone", "Cono di particelle", "Cône de particules", "Partikelkegel", "Cono de partículas", "Конус из частиц"],
  ["Flower", "Fiore", "Fleur", "Blume", "Flor", "Цветок"],
  ["Circle", "Cerchio", "Cercle", "Kreis", "Círculo", "Круг"],
  ["Cover blur", "Copertina sfocata", "Pochette floue", "Unscharfes Cover", "Portada difuminada", "Размытая обложка"],
  ["Glow", "Bagliore", "Lueur", "Schimmer", "Resplandor", "Сияние"],
  ["Ocean", "Oceano", "Océan", "Ozean", "Océano", "Океан"],
  ["Energy saver", "Risparmio energetico", "Économie d’énergie", "Energiesparmodus", "Ahorro de energía", "Экономия энергии"],
  ["Lyrics", "Testo", "Paroles", "Songtext", "Letra", "Текст песни"],
  ["Looking for lyrics…", "Cerco il testo…", "Recherche des paroles…", "Songtext wird gesucht…", "Buscando la letra…", "Ищем текст песни…"],
  ["Lyrics not available", "Testo non disponibile", "Paroles indisponibles", "Kein Songtext verfügbar", "Letra no disponible", "Текст песни недоступен"],
  ["No lyrics were found for this track.", "Non è stato trovato il testo di questo brano.", "Aucune parole n’a été trouvée pour ce titre.", "Für diesen Titel wurde kein Songtext gefunden.", "No se ha encontrado la letra de esta canción.", "Для этого трека текст не найден."],
  ["These lyrics aren’t synced", "Testo non sincronizzato", "Paroles non synchronisées", "Songtext nicht synchronisiert", "Letra sin sincronizar", "Текст не синхронизирован"],
  ["Lyrics from file", "Testo dal file", "Paroles du fichier", "Songtext aus der Datei", "Letra del archivo", "Текст из файла"],
  ["Lyrics from LRCLIB", "Testo da LRCLIB", "Paroles de LRCLIB", "Songtext von LRCLIB", "Letra de LRCLIB", "Текст с LRCLIB"],
  ["Instrumental", "Strumentale", "Instrumental", "Instrumental", "Instrumental", "Инструментал"],
];

const indexes: Record<string, number> = { it: 1, fr: 2, de: 3, es: 4, ru: 5 };
const labels = new Map(strings.map((row) => [row[0], row]));

export function stageText(key: string) {
  return labels.get(key)?.[indexes[language()]] ?? t(key);
}
