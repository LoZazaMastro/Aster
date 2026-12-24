import type { Catalog } from "../i18n";

const entries = [
  ["Activities", "Attività in corso", "Activités en cours", "Laufende Aktivitäten", "Actividades en curso", "Текущие операции"],
  ["In progress", "In corso", "En cours", "Läuft", "En curso", "Выполняется"],
  ["Cancel activity", "Annulla operazione", "Annuler l’opération", "Vorgang abbrechen", "Cancelar operación", "Отменить операцию"],
  ["Cancel this activity?", "Annullare l’operazione?", "Annuler cette opération ?", "Diesen Vorgang abbrechen?", "¿Cancelar esta operación?", "Отменить эту операцию?"],
  ["Open client", "Apri il client", "Ouvrir le client", "Client öffnen", "Abrir el cliente", "Открыть клиент"],
  ["Your game updates", "Aggiornamenti dei tuoi giochi", "Mises à jour de tes jeux", "Updates für deine Spiele", "Actualizaciones de tus juegos", "Обновления твоих игр"],
  ["Aster activities", "Operazioni di Aster", "Activités d’Aster", "Aster-Aktivitäten", "Actividades de Aster", "Операции Aster"],
  ["Stremio downloads", "Download di Stremio", "Téléchargements de Stremio", "Stremio-Downloads", "Descargas de Stremio", "Загрузки Stremio"],
  ["Update all", "Aggiorna tutto", "Tout mettre à jour", "Alle aktualisieren", "Actualizar todo", "Обновить всё"],
  ["Update game", "Aggiorna", "Mettre à jour", "Aktualisieren", "Actualizar", "Обновить"],
  ["Updating games…", "Aggiornamento in corso…", "Mise à jour en cours…", "Aktualisierung läuft…", "Actualización en curso…", "Идёт обновление…"],
  ["Update paused", "Aggiornamento in pausa", "Mise à jour en pause", "Update pausiert", "Actualización en pausa", "Обновление приостановлено"],
  ["Downloading update… {percent}%", "Download dell’aggiornamento… {percent}%", "Téléchargement de la mise à jour… {percent} %", "Update wird heruntergeladen… {percent} %", "Descargando la actualización… {percent} %", "Загрузка обновления… {percent}%"],
  ["Applying update… {percent}%", "Applicazione dell’aggiornamento… {percent}%", "Application de la mise à jour… {percent} %", "Update wird angewendet… {percent} %", "Aplicando la actualización… {percent} %", "Установка обновления… {percent}%"],
  ["Steam didn't take {count} updates", "Steam non ha accettato {count} aggiornamenti", "Steam n’a pas pris {count} mises à jour", "Steam hat {count} Updates nicht übernommen", "Steam no aceptó {count} actualizaciones", "Steam не принял обновлений: {count}"],
  ["Couldn't resume {name}: {error}", "Impossibile riprendere {name}: {error}", "Impossible de reprendre {name} : {error}", "{name} konnte nicht fortgesetzt werden: {error}", "No se pudo reanudar {name}: {error}", "Не удалось продолжить {name}: {error}"],
  ["Steam scheduled it for {date}", "Steam l’ha programmato per {date}", "Steam l’a programmée pour le {date}", "Von Steam geplant für {date}", "Steam la programó para el {date}", "Steam запланировал на {date}"],
  ["Paused while a game is running", "In pausa durante il gioco", "En pause pendant qu’un jeu est en cours", "Pausiert, solange ein Spiel läuft", "En pausa mientras hay un juego en curso", "Приостановлено, пока идёт игра"],
  ["No progress while a game is running", "Download fermo durante il gioco", "Aucune progression pendant qu’un jeu est en cours", "Kein Fortschritt, solange ein Spiel läuft", "Sin avance mientras hay un juego en curso", "Нет прогресса, пока идёт игра"],
  // The step a download or a move is really at (util.ts installLabel, gameMove.ts).
  ["Verifying files…", "Verifica dei file…", "Vérification des fichiers…", "Dateien werden geprüft…", "Verificando archivos…", "Проверка файлов…"],
  ["Verifying files… {percent}%", "Verifica dei file… {percent}%", "Vérification des fichiers… {percent} %", "Dateien werden geprüft… {percent} %", "Verificando archivos… {percent} %", "Проверка файлов… {percent}%"],
  ["Waiting to retry · {time}", "In attesa di riprovare · {time}", "En attente d’un nouvel essai · {time}", "Warten auf neuen Versuch · {time}", "Esperando para reintentar · {time}", "Ожидание повтора · {time}"],
  ["Retrying…", "Nuovo tentativo…", "Nouvel essai…", "Neuer Versuch…", "Reintentando…", "Повторная попытка…"],
  ["File in use · retrying in {time}", "File in uso · nuovo tentativo tra {time}", "Fichier utilisé · nouvel essai dans {time}", "Datei wird verwendet · neuer Versuch in {time}", "Archivo en uso · reintento en {time}", "Файл занят · повтор через {time}"],
] as const;

export const activityPanelStrings = Object.fromEntries(["it", "fr", "de", "es", "ru"].map((language, index) => [
  language, Object.fromEntries(entries.map(([key, ...translations]) => [key, translations[index]])),
])) as Record<string, Catalog>;
