import type { Catalog } from "../i18n";

const rows = [
  ["Steam needs your response", "Steam attende una risposta", "Steam attend votre réponse", "Steam wartet auf deine Antwort", "Steam está esperando tu respuesta", "Steam ждёт вашего ответа"],
  ["Reading the Steam dialog…", "Lettura del dialogo di Steam…", "Lecture de la boîte de dialogue Steam…", "Steam-Dialog wird gelesen…", "Leyendo el diálogo de Steam…", "Чтение диалога Steam…"],
  ["This Xenia question has changed.", "La richiesta di Xenia è cambiata.", "La demande de Xenia a changé.", "Die Anfrage von Xenia hat sich geändert.", "La pregunta de Xenia ha cambiado.", "Запрос Xenia изменился."],
  ["Continue without the guide", "Continua senza la guida", "Continuer sans le guide", "Ohne Leitfaden fortfahren", "Continuar sin la guía", "Продолжить без руководства"],
  ["Open the Xenia guide", "Apri la guida di Xenia", "Ouvrir le guide Xenia", "Xenia-Leitfaden öffnen", "Abrir la guía de Xenia", "Открыть руководство Xenia"],
  ["Xenia is for games from your Xbox 360. Its team does not support unauthorized copies. Open the quickstart guide?", "Usa Xenia con i giochi della tua Xbox 360. Il progetto non offre assistenza per le copie non autorizzate. Vuoi aprire la guida introduttiva?", "Utilisez Xenia avec les jeux de votre Xbox 360. L’équipe ne prend pas en charge les copies non autorisées. Ouvrir le guide de démarrage ?", "Nutze Xenia mit Spielen von deiner Xbox 360. Das Projekt bietet keinen Support für nicht autorisierte Kopien. Möchtest du die Kurzanleitung öffnen?", "Usa Xenia con los juegos de tu Xbox 360. El proyecto no ofrece asistencia para copias no autorizadas. ¿Quieres abrir la guía de inicio?", "Используйте Xenia с играми с вашей Xbox 360. Проект не поддерживает неавторизованные копии. Открыть краткое руководство?"],
  ["Waiting for Steam…", "In attesa di Steam…", "En attente de Steam…", "Warten auf Steam…", "Esperando a Steam…", "Ожидание Steam…"],
  ["Steam's background update control isn't available", "Comando di aggiornamento in background di Steam non disponibile", "La commande de mise à jour Steam en arrière-plan est indisponible", "Die Steam-Steuerung für Hintergrundupdates ist nicht verfügbar", "El control de actualización de Steam en segundo plano no está disponible", "Управление фоновыми обновлениями Steam недоступно"],
  ["Steam no longer reports a pending update for this game", "Steam non segnala più un aggiornamento in attesa per questo gioco", "Steam ne signale plus de mise à jour en attente pour ce jeu", "Steam meldet kein ausstehendes Update mehr für dieses Spiel", "Steam ya no indica una actualización pendiente para este juego", "В Steam больше нет ожидающего обновления для этой игры"],
  ["Steam hasn't confirmed the update", "Steam non ha confermato l’aggiornamento", "Steam n’a pas confirmé la mise à jour", "Steam hat das Update nicht bestätigt", "Steam no ha confirmado la actualización", "Steam не подтвердил обновление"],
  ["Open the Steam dialog", "Apri il dialogo di Steam", "Ouvrir la boîte de dialogue Steam", "Steam-Dialog öffnen", "Abrir el diálogo de Steam", "Открыть диалог Steam"],
  ["Steam needs a response in its own window to continue.", "Per continuare, rispondi nella finestra di Steam.", "Pour continuer, répondez dans la fenêtre Steam.", "Antworte im Steam-Fenster, um fortzufahren.", "Para continuar, responde en la ventana de Steam.", "Чтобы продолжить, ответьте в окне Steam."],
  ["This Steam question has changed.", "La richiesta di Steam è cambiata.", "La demande de Steam a changé.", "Die Steam-Abfrage hat sich geändert.", "La solicitud de Steam ha cambiado.", "Запрос Steam изменился."],
] as const;

export const steamDialogStrings: Record<string, Catalog> = Object.fromEntries(
  ["it", "fr", "de", "es", "ru"].map((language, index) => [
    language, Object.fromEntries(rows.map(([source, ...translations]) => [source, translations[index]])),
  ]),
);
