import type { Catalog } from "../i18n";

// Settings → System → Aster updates (asterUpdate.ts, AsterUpdates.tsx) and the errors of aster_update.rs.
const entries = [
  ["New update available", "Nuovo aggiornamento disponibile", "Nouvelle mise à jour disponible", "Neues Update verfügbar", "Nueva actualización disponible", "Доступно новое обновление"],
  ["Aster updates", "Aggiornamenti di Aster", "Mises à jour d’Aster", "Aster-Updates", "Actualizaciones de Aster", "Обновления Aster"],
  ["Check for a new version of Aster, read what changes and install it from here.", "Controlla se c’è una nuova versione di Aster, leggi cosa cambia e installala da qui.", "Vérifiez s’il existe une nouvelle version d’Aster, découvrez ce qui change et installez-la d’ici.", "Prüfe, ob es eine neue Aster-Version gibt, lies, was sich ändert, und installiere sie von hier.", "Comprueba si hay una nueva versión de Aster, mira qué cambia e instálala desde aquí.", "Проверьте, есть ли новая версия Aster, посмотрите, что изменилось, и установите её отсюда."],
  ["Version {version}", "Versione {version}", "Version {version}", "Version {version}", "Versión {version}", "Версия {version}"],
  ["Looking for Aster updates", "Cerco aggiornamenti di Aster", "Recherche de mises à jour d’Aster", "Suche nach Aster-Updates", "Buscando actualizaciones de Aster", "Поиск обновлений Aster"],
  ["Aster is up to date", "Aster è aggiornato", "Aster est à jour", "Aster ist auf dem neuesten Stand", "Aster está al día", "Aster обновлён"],
  ["Aster {version} is available", "È disponibile Aster {version}", "Aster {version} est disponible", "Aster {version} ist verfügbar", "Aster {version} está disponible", "Доступна версия Aster {version}"],
  ["Updating Aster", "Aggiorno Aster", "Mise à jour d’Aster", "Aster wird aktualisiert", "Actualizando Aster", "Обновление Aster"],
  ["Update successful", "Aggiornamento riuscito", "Mise à jour réussie", "Update erfolgreich", "Actualización completada", "Обновление установлено"],
  ["The update didn’t go through", "L’aggiornamento non è andato a buon fine", "La mise à jour n’a pas abouti", "Das Update hat nicht geklappt", "La actualización no se completó", "Обновление не удалось"],
  ["Aster stays open while the update installs.", "Aster resta aperto mentre l’aggiornamento si installa.", "Aster reste ouvert pendant l’installation de la mise à jour.", "Aster bleibt geöffnet, während das Update installiert wird.", "Aster sigue abierto mientras se instala la actualización.", "Aster остаётся открытым, пока устанавливается обновление."],
  ["Restart Aster to start using version {version}.", "Riavvia Aster per usare la versione {version}.", "Redémarrez Aster pour utiliser la version {version}.", "Starte Aster neu, um Version {version} zu verwenden.", "Reinicia Aster para usar la versión {version}.", "Перезапустите Aster, чтобы перейти на версию {version}."],
  ["Restart Aster", "Riavvia Aster", "Redémarrer Aster", "Aster neu starten", "Reiniciar Aster", "Перезапустить Aster"],
  ["I’ll do it later", "Lo farò più tardi", "Je le ferai plus tard", "Später", "Lo haré más tarde", "Позже"],
  ["What’s new", "Novità", "Nouveautés", "Neuerungen", "Novedades", "Что нового"],
  ["Released on {date}", "Pubblicato il {date}", "Publiée le {date}", "Veröffentlicht am {date}", "Publicada el {date}", "Выпущена {date}"],
  ["See what’s new and update", "Guarda le novità e aggiorna", "Découvrez les nouveautés et mettez à jour", "Neuerungen ansehen und aktualisieren", "Mira las novedades y actualiza", "Посмотрите, что нового, и обновите"],
  ["Couldn't reach GitHub to check for updates", "Non riesco a raggiungere GitHub per cercare aggiornamenti", "Impossible de joindre GitHub pour rechercher des mises à jour", "GitHub ist nicht erreichbar, Updates können nicht gesucht werden", "No se puede acceder a GitHub para buscar actualizaciones", "Не удалось связаться с GitHub для проверки обновлений"],
  ["This release has no installer for Windows yet", "Questa versione non ha ancora un installer per Windows", "Cette version n’a pas encore de programme d’installation pour Windows", "Für diese Version gibt es noch kein Installationsprogramm für Windows", "Esta versión aún no tiene instalador para Windows", "У этой версии пока нет установщика для Windows"],
  ["The update couldn't be downloaded", "Non sono riuscito a scaricare l’aggiornamento", "Impossible de télécharger la mise à jour", "Das Update konnte nicht heruntergeladen werden", "No se pudo descargar la actualización", "Не удалось скачать обновление"],
  ["The downloaded update is damaged. Try again", "L’aggiornamento scaricato è danneggiato. Riprova", "La mise à jour téléchargée est endommagée. Réessayez", "Das heruntergeladene Update ist beschädigt. Versuch es noch einmal", "La actualización descargada está dañada. Inténtalo de nuevo", "Скачанное обновление повреждено. Попробуйте ещё раз"],
  ["Windows didn't get permission to install the update", "Windows non ha ricevuto il permesso di installare l’aggiornamento", "Windows n’a pas reçu l’autorisation d’installer la mise à jour", "Windows hat keine Erlaubnis bekommen, das Update zu installieren", "Windows no recibió permiso para instalar la actualización", "Windows не получила разрешения на установку обновления"],
  ["The update couldn't be installed", "Non sono riuscito a installare l’aggiornamento", "Impossible d’installer la mise à jour", "Das Update konnte nicht installiert werden", "No se pudo instalar la actualización", "Не удалось установить обновление"],
  ["Aster couldn't restart. Close it and open it again", "Aster non è riuscito a riavviarsi. Chiudilo e riaprilo", "Aster n’a pas pu redémarrer. Fermez-le puis rouvrez-le", "Aster konnte nicht neu starten. Schließe es und öffne es wieder", "Aster no pudo reiniciarse. Ciérralo y vuelve a abrirlo", "Aster не удалось перезапустить. Закройте и откройте его снова"],
] as const;

export const asterUpdateStrings: Record<string, Catalog> = Object.fromEntries(
  ["it", "fr", "de", "es", "ru"].map((language, index) => [
    language,
    Object.fromEntries(entries.map(([source, ...translations]) => [source, translations[index]])),
  ]),
);
