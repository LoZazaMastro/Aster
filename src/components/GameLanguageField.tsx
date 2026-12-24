import { useState } from "react";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { languageNames, setGameLanguage, type GameLanguages } from "../gameLanguages";
import { toast } from "../store";
import type { Game } from "../types";
import { useHints } from "./Hints";
import { PreferenceDropdown } from "./PreferenceDropdown";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";

/**
 * «Game language» among a game's Properties: the dropdown Settings uses, full width like the
 * text fields beside it. Shown only for a game with more than one language (gameLanguages.ts).
 */
export function GameLanguageField({ game, languages, selected, open, onOpen, onClose, onSelect }: {
  game: Game; languages: GameLanguages; selected: boolean; open: boolean;
  onOpen: () => void; onClose: () => void; onSelect: () => void;
}) {
  const [focus, setFocus] = useState(languages.current);
  const name = languageNames(languages.options.map((option) => option.code));
  const options = languages.options.map((option) => ({ id: option.id, label: name(option.code) }));
  const current = languages.options.find((option) => option.id === languages.current);
  const choose = (id: string) => {
    onClose();
    if (id === languages.current) return;
    void setGameLanguage(game, id).catch((error) => toast(errorText(error), "warn", "system", game.id));
  };
  const show = () => {
    setFocus(languages.current);
    onSelect();
    onOpen();
  };
  useInput((action) => {
    if (action === "b") return onClose();
    if (action === "a") return choose(focus);
    if (action === "up" || action === "down") {
      const at = options.findIndex((option) => option.id === focus);
      const next = options[at + (action === "up" ? -1 : 1)];
      return next ? setFocus(next.id) : "edge";
    }
    return "silent";
  }, Layer.modal, open);
  useHints([["a", "Select"], ["b", "Back"]], Layer.modal, open);
  return <div className="game-launch-options-control" data-game-menu-action="property-language">
    <PreferenceDropdown id="property-language" label={t("Game language")} leading={<SettingsShortcutIcon id="install-language" />}
      selected={languages.current} display={current ? name(current.code) : undefined} options={options}
      open={open} focused={selected} optionFocus={focus} onOpen={() => open ? onClose() : show()} onFocus={onSelect}
      onFocusOption={setFocus} onSelect={choose} onDismiss={onClose} />
  </div>;
}
