import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties, KeyboardEvent } from "react";
import { createPortal } from "react-dom";

type Option<T> = { value: T; label: string; hint?: string };

export function Dropdown<T extends string>({
  value, options, onChange, ariaLabel, width, disabled = false, className = "rounded-lg px-2.5 py-1 text-xs",
}: {
  value: T;
  options: readonly Option<T>[];
  onChange: (value: T) => void;
  ariaLabel: string;
  width?: number;
  disabled?: boolean;
  className?: string;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const typing = useRef({ text: "", at: 0 });
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [placement, setPlacement] = useState<CSSProperties>();
  const selected = options.findIndex((option) => option.value === value);
  const blocked = disabled || options.length === 0;
  const expanded = open && !blocked;
  const activeIndex = Math.min(active, options.length - 1);

  function show(at: number) {
    if (blocked) return;
    typing.current = { text: "", at: 0 };
    setActive(at);
    setPlacement(undefined);
    setOpen(true);
  }

  function choose(index: number) {
    const option = options[index];
    setOpen(false);
    if (option && option.value !== value) onChange(option.value);
  }

  useLayoutEffect(() => {
    if (!expanded) return;
    const update = () => {
      const rect = trigger.current?.getBoundingClientRect();
      const menu = list.current;
      if (!rect || !menu) return;
      // Close rather than leave a detached menu when the trigger scrolls out of its pane.
      let visibleTop = 0;
      let visibleBottom = window.innerHeight;
      for (let p = trigger.current?.parentElement; p && p !== document.body; p = p.parentElement) {
        if (/(auto|scroll|hidden|clip)/.test(getComputedStyle(p).overflowY)) {
          const pane = p.getBoundingClientRect();
          visibleTop = Math.max(visibleTop, pane.top);
          visibleBottom = Math.min(visibleBottom, pane.bottom);
        }
      }
      if (rect.bottom <= visibleTop || rect.top >= visibleBottom) {
        setOpen(false);
        return;
      }
      const gap = 6, inset = 8;
      const below = Math.max(0, window.innerHeight - rect.bottom - gap - inset);
      const above = Math.max(0, rect.top - gap - inset);
      const flip = below < Math.min(menu.scrollHeight + 2, 272) && above > below;
      const minWidth = Math.max(0, Math.min(Math.max(rect.width, 132), window.innerWidth - 2 * inset));
      const rightEdge = Math.max(inset, window.innerWidth - inset - minWidth);
      const left = Math.min(Math.max(inset, rect.left), rightEdge);
      setPlacement({
        left, width: minWidth, maxHeight: Math.min(flip ? above : below, 272),
        ...(flip ? { bottom: window.innerHeight - rect.top + gap } : { top: rect.bottom + gap }),
      });
    };
    update();
    window.addEventListener("resize", update);
    // Scroll in the list itself does not move the trigger.
    const scroll = (event: Event) => {
      if (event.target !== list.current) update();
    };
    window.addEventListener("scroll", scroll, true);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", scroll, true);
    };
  }, [expanded, options.length]);

  useEffect(() => {
    if (blocked) setOpen(false);
  }, [blocked]);

  useEffect(() => {
    if (!expanded) return;
    const outside = (event: PointerEvent) => {
      const node = event.target as Node;
      if (!trigger.current?.contains(node) && !list.current?.contains(node)) setOpen(false);
    };
    const close = () => setOpen(false);
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", close);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", close);
    };
  }, [expanded]);

  useLayoutEffect(() => {
    if (!expanded || !placement) return;
    const menu = list.current;
    const row = menu?.children[activeIndex] as HTMLElement | undefined;
    if (!menu || !row) return;
    if (row.offsetTop < menu.scrollTop) menu.scrollTop = row.offsetTop;
    else if (row.offsetTop + row.offsetHeight > menu.scrollTop + menu.clientHeight) {
      menu.scrollTop = row.offsetTop + row.offsetHeight - menu.clientHeight;
    }
  }, [expanded, activeIndex, placement]);

  function keyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (blocked || event.nativeEvent.isComposing) return;
    const { key } = event;
    if (key === "Tab") { setOpen(false); return; }
    if (key === "Escape" && expanded) {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      return;
    }
    if (key === "Enter" || key === " ") {
      event.preventDefault();
      if (expanded) choose(activeIndex);
      else show(Math.max(0, selected));
      return;
    }
    if (key === "ArrowUp" || key === "ArrowDown" || key === "Home" || key === "End") {
      event.preventDefault();
      const next = key === "Home" ? 0 : key === "End" ? options.length - 1
        : expanded ? Math.min(options.length - 1, Math.max(0, activeIndex + (key === "ArrowDown" ? 1 : -1)))
        : selected >= 0 ? selected : key === "ArrowDown" ? 0 : options.length - 1;
      if (expanded) setActive(next);
      else show(next);
      return;
    }
    if (key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      const now = Date.now();
      const letter = key.toLocaleLowerCase();
      const previous = now - typing.current.at < 650 ? typing.current.text : "";
      const search = (prefix: string, after: number) =>
        Array.from({ length: options.length }, (_, offset) => (after + 1 + offset) % options.length)
          .find((i) => options[i].label.toLocaleLowerCase().startsWith(prefix));
      const from = expanded ? activeIndex : selected;
      let prefix = previous + letter;
      let index = search(prefix, previous ? from - 1 + options.length : from);
      if (index === undefined) {
        prefix = letter;
        index = search(prefix, from);
      }
      if (index !== undefined) {
        event.preventDefault();
        if (expanded) setActive(index);
        else show(index);
        typing.current = { text: prefix, at: now };
      }
    }
  }

  return (
    <>
      <button
        ref={trigger}
        type="button"
        role="combobox"
        aria-label={ariaLabel}
        aria-expanded={expanded}
        aria-controls={expanded ? id : undefined}
        aria-activedescendant={expanded ? `${id}-${activeIndex}` : undefined}
        disabled={blocked}
        title={options[selected]?.label}
        className={`app-dropdown ${className}`}
        style={{ width }}
        onClick={() => expanded ? setOpen(false) : show(Math.max(0, selected))}
        onBlur={() => setOpen(false)}
        onKeyDown={keyDown}
      >
        <span className="app-dropdown__value">
          {width === undefined && options.map((option) => (
            <span key={option.value} className="app-dropdown__measure" aria-hidden="true">{option.label}</span>
          ))}
          <span className="app-dropdown__label">{options[selected >= 0 ? selected : 0]?.label}</span>
        </span>
        <svg className="app-dropdown__chevron" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
          <path d="m2.5 4.5 3.5 3.5 3.5-3.5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
      {expanded && createPortal(
        <div ref={list} id={id} role="listbox" aria-label={ariaLabel}
          className="app-dropdown__menu" style={placement ?? { visibility: "hidden" }}
          onMouseDown={(event) => event.preventDefault()}>
          {options.map((option, index) => (
            <div key={option.value} id={`${id}-${index}`} role="option" aria-selected={index === selected}
              data-active={index === activeIndex} title={option.hint ?? option.label}
              className="app-dropdown__option"
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => choose(index)}>
              <span>{option.label}</span>
              <svg width="13" height="13" viewBox="0 0 13 13" aria-hidden="true">
                <path d="m2.5 6.5 2.5 2.5 5-5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </div>
          ))}
        </div>, document.body,
      )}
    </>
  );
}
