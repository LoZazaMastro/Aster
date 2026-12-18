import { pagePopupHost } from "../surface";
import { backdropDismiss } from "./backdropDismiss";
import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { panelEntry, usePanelEntry } from "../panelMotion";
import { motion, useReducedMotion } from "motion/react";
import { errorText } from "../i18n";
import { Layer, useInput, useTextEntry } from "../input";
import { useHints } from "./Hints";
import { focusKeyboardField, repeatKeyboardButton, useKeyboard, useKeyboardHints } from "./Keyboard";
import { KeyboardCaret } from "./KeyboardCaret";
import { InlineKeyboard } from "./InlineKeyboard";

type TextPromptProps = {
  title: string;
  hint: string;
  initial: string;
  onDone: (value: string | null) => void;
  onSubmit?: (value: string) => Promise<void>;
  passHome?: boolean;
  masked?: boolean;
  multiline?: boolean;
  maxLength?: number;
  inputPriority?: number;
  presentation?: "onboarding";
  portalHost?: HTMLElement;
};

export function TextPrompt({ presentation, ...props }: TextPromptProps) {
  return presentation === "onboarding" ? <OnboardingTextPrompt {...props} /> : <InlineTextPrompt {...props} />;
}

function InlineTextPrompt({ title, hint, initial, onDone, masked, multiline, maxLength, passHome, inputPriority }: TextPromptProps) {
  const [value, setValue] = useState(initial);
  const input = useRef<HTMLInputElement>(null);
  const textArea = useRef<HTMLTextAreaElement>(null);
  const id = useId();
  const hintId = id + "-hint";
  const attributes = {
    id, value, maxLength,
    "aria-describedby": hint ? hintId : undefined,
    onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => setValue(event.target.value),
    inputMode: "none" as const,
    className: "aster-keyboard-field",
    spellCheck: false,
  };
  return <InlineKeyboard field={multiline ? textArea : input} value={value} onChange={setValue}
    restoreOnCancel={false} onConfirm={(text) => onDone(text.trim())} onCancel={() => onDone(null)}
    multiline={multiline} maxLength={maxLength} passHome={passHome} inputPriority={inputPriority}>
    <div className="aster-inline-field">
      <label htmlFor={id}>{title}</label>
      <div className="aster-keyboard-input-wrap">
        {multiline ? <textarea {...attributes} ref={textArea} rows={3} />
          : <input {...attributes} ref={input} type={masked ? "password" : "text"} autoComplete={masked ? "off" : undefined} />}
        {!multiline && <KeyboardCaret field={input} value={value} active />}
      </div>
      {hint && <p id={hintId}>{hint}</p>}
    </div>
  </InlineKeyboard>;
}

/** Preserve full-screen text entry during first-run setup. */
function OnboardingTextPrompt({
  title, hint, initial, onDone, onSubmit, passHome = false, masked = false, multiline = false, maxLength,
  inputPriority = Layer.modal + 5, portalHost,
}: TextPromptProps) {
  const [text, setText] = useState(initial);
  const input = useRef<HTMLInputElement>(null);
  const textarea = useRef<HTMLTextAreaElement>(null);
  const field = multiline ? textarea : input;
  const titleId = useId();
  const hintId = useId();
  const reduced = useReducedMotion();
  const animateEntry = usePanelEntry();
  const [closing, setClosing] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const submitted = useRef(false);
  const timeout = useRef(0);
  const close = (value: string | null) => {
    if (closing || timeout.current) return;
    if (reduced) return onDone(value);
    setClosing(true);
    timeout.current = window.setTimeout(() => {
      timeout.current = 0;
      setClosing(false);
      onDone(value);
    }, 150);
  };
  const confirm = () => {
    if (!onSubmit) return close(text.trim());
    if (submitted.current || closing) return;
    submitted.current = true;
    setSubmitting(true);
    setSubmitError("");
    void onSubmit(text).then(() => close(text), (error) => setSubmitError(errorText(error))).finally(() => {
      submitted.current = false;
      setSubmitting(false);
      field.current?.focus({ preventScroll: true });
    });
  };
  useEffect(() => () => window.clearTimeout(timeout.current), []);
  useLayoutEffect(() => {
    const focused = focusKeyboardField(field.current);
    focused?.setSelectionRange(focused.value.length, focused.value.length);
  }, [field]);
  const kb = useKeyboard({ field, value: text, onChange: setText, onDone: confirm, multiline, maxLength });
  useTextEntry(passHome);
  useInput((a, repeat, phase) => {
    if (closing || submitting) return "silent";
    if (a === "b" && !kb.choosingVariant) return close(null);
    if (a === "home" && passHome) return false;
    if (a === "menu" && !kb.choosingVariant) return confirm();
    const r = kb.handle(a, repeat, phase);
    return r === false ? "silent" : r;
  }, inputPriority, true, (action) => !closing && !submitting && repeatKeyboardButton(action));
  const hints = useKeyboardHints(multiline);
  useHints([...hints, ["b", "Cancel"]], inputPriority);
  const handleKey = (event: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    if (multiline && (event.key === "ArrowUp" || event.key === "ArrowDown")) event.stopPropagation();
    if (event.key !== "Enter") return;
    event.stopPropagation();
    if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 || (multiline && !(event.ctrlKey || event.metaKey))) return;
    event.preventDefault();
    if (!event.repeat) confirm();
  };
  const overlay = <motion.div className="prompt aster-text-prompt" {...backdropDismiss(() => { if (!closing && !submitting) close(null); })} role="dialog" aria-modal="true" aria-busy={submitting || undefined} aria-labelledby={titleId}
    initial={false} animate={{ opacity: closing ? 0 : 1 }} transition={{ duration: reduced ? 0 : .15 }}>
      <motion.div className="prompt-card" {...panelEntry(animateEntry)}>
        <h2 id={titleId}>{title}</h2>
        <div className="aster-keyboard-input-wrap">
          {multiline ? <textarea ref={textarea} className="prompt-input aster-keyboard-field" rows={4}
            value={text} maxLength={maxLength} readOnly={closing || submitting} onChange={(event) => setText(event.target.value)}
            aria-labelledby={titleId} aria-describedby={hint ? hintId : undefined} inputMode="none" onKeyDown={handleKey} />
          : <input ref={input} className="prompt-input aster-keyboard-field" type={masked ? "password" : "text"}
            autoComplete={masked ? "off" : undefined} value={text} readOnly={closing || submitting} onChange={(event) => setText(event.target.value)}
            aria-labelledby={titleId} aria-describedby={hint ? hintId : undefined} spellCheck={false}
            inputMode="none" maxLength={maxLength} onKeyDown={handleKey} />}
          {!multiline && <KeyboardCaret field={input} value={text} active={!closing} />}
        </div>
        {hint && <p className="prompt-hint" id={hintId}>{hint}</p>}
        {submitError && <p className="prompt-hint prompt-error" role="alert">{submitError}</p>}{kb.view(!closing && !submitting)}
      </motion.div>
    </motion.div>;
  const surface = portalHost ?? pagePopupHost();
  return surface ? createPortal(overlay, surface) : overlay;
}
