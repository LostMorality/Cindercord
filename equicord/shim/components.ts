// SPDX-License-Identifier: GPL-3.0-or-later
// Equicord's @components and Discord's form/modal components, for the render walker
// (render.ts): text components become plain host elements so their words reach accessories,
// sheets and tooltips; pressable ones (Button, Clickable, switches, inputs) are markers the shim
// reads by props and leaves out of text. A modal (openModal) is shown as a Phoenix sheet: its
// heading as the title, its text as the body, and its buttons as the sheet's options.

import { createElement, Fragment } from "./react";
import { HookHost, find, isEl, marker, markerName, resolve, shortLabel, toText, walk, warnOnce, type El } from "./render";

type Props = Record<string, unknown> & { children?: unknown };

const host = (tag: string) =>
  function (props: Props) {
    const { children, ...rest } = props ?? {};
    return createElement(tag, rest, children as never);
  };

// Text
export const Text = function Text(props: Props) {
  const tag = typeof props?.tag === "string" ? (props.tag as string) : "div";
  const { children, tag: _t, ...rest } = props ?? {};
  return createElement(tag, rest, children as never);
};
export const BaseText = Text;
export const Heading = function Heading(props: Props) {
  const { children, tag, ...rest } = props ?? {};
  return createElement(typeof tag === "string" ? tag : "h5", rest, children as never);
};
export const Paragraph = host("p");
export const Span = host("span");
export const Divider = () => createElement("hr", null);
export const ErrorCard = host("div");
export const Card = host("div");
export const Flex = host("div");
export const Grid = host("div");
export const Notice = function Notice(props: Props) {
  if (props?.hidden) return null;
  return createElement("div", null, props?.children as never);
};
export const Link = function Link(props: Props) {
  const { children, href, ...rest } = props ?? {};
  return createElement("a", { ...rest, href }, (children ?? href) as never);
};
export const CodeBlock = function CodeBlock(props: Props) {
  return createElement("pre", null, String(props?.content ?? props?.children ?? ""));
};
export const InlineCode = function InlineCode(props: Props) {
  return createElement("code", null, props?.children as never);
};
export const ExpandableSection = function ExpandableSection(props: Props) {
  const Content = props?.renderContent as unknown;
  return createElement(Fragment, null, props?.children as never, typeof Content === "function" ? createElement(Content as never, null) : null);
};

// Pressables and inputs: read by props, silent in text.
export const Button = Object.assign(marker("Button"), {
  Looks: { FILLED: "filled", OUTLINED: "outlined", LINK: "link", BLANK: "blank" },
  Colors: { BRAND: "brand", RED: "red", GREEN: "green", PRIMARY: "primary", TRANSPARENT: "transparent", WHITE: "white", LINK: "link" },
  Sizes: { NONE: "none", TINY: "tiny", SMALL: "small", MEDIUM: "medium", LARGE: "large", MIN: "min", MAX: "max", ICON: "icon" },
});
export const LinkButton = marker("Button");
export const TextButton = marker("Button");
export const Clickable = marker("Clickable");
export const Switch = marker("Switch");
export const FormSwitch = marker("Switch");
export const TextInput = marker("TextInput");
export const TextArea = marker("TextInput");
export const Select = marker("Select");
export const SearchableSelect = marker("Select");
export const Slider = marker("Slider");
export const Checkbox = marker("Switch");
export const RadioGroup = marker("Select");

// Discord's Tooltip takes a render function as children.
export function Tooltip(props: Props) {
  const c = props?.children;
  if (typeof c === "function") {
    return (c as (p: Props) => unknown)({ onMouseEnter() {}, onMouseLeave() {}, onClick() {}, onContextMenu() {}, "aria-label": props?.text });
  }
  return (c ?? null) as never;
}
export const TooltipContainer = function TooltipContainer(props: Props) {
  return (props?.children ?? null) as never;
};

export const Forms = {
  FormTitle: host("h5"),
  FormText: host("div"),
  FormSection: host("section"),
  FormDivider: Divider,
};

// Modals
export const ModalRoot = marker("ModalRoot");
export const ModalHeader = marker("ModalHeader");
export const ModalContent = marker("ModalContent");
export const ModalFooter = marker("ModalFooter");
export const ModalCloseButton = marker("Button");
export const ModalSize = { SMALL: "small", MEDIUM: "medium", LARGE: "large", DYNAMIC: "dynamic" };
export const ModalTransitionState = { ENTERING: 0, ENTERED: 1, EXITING: 2, EXITED: 3, HIDDEN: 4 };

let modalSeq = 0;
const openModals = new Map<string, () => void>();
// Options a sheet shows at most. A modal's footer buttons (its actions) always make the cut.
const MAX_OPTIONS = 12;

type Sheet = { title: string; text: string; monospace: boolean; labels: string[]; buttons: El[] };

/** What a rendered modal shows as a sheet: title, text, and its buttons as options. */
function sheetOf(tree: unknown): Sheet {
  const header = find(tree, (el) => markerName(el.type) === "ModalHeader");
  const heading = header ?? find(tree, (el) => typeof el.type === "string" && /^h[1-6]$/.test(el.type));
  const title = heading ? toText(heading) : "";
  const text = toText(header ? stripEl(tree, header) : tree) || " ";
  const footer = find(tree, (el) => markerName(el.type) === "ModalFooter");
  const pressable = (el: El) => {
    if (markerName(el.type) !== "Button" || typeof el.props.onClick !== "function" || el.props.disabled) return false;
    return !!(toText(el.props.children) || (typeof el.props["aria-label"] === "string" && el.props["aria-label"]));
  };
  const inFooter: El[] = [];
  if (footer) walk(footer.props.children, (el) => void (pressable(el) && inFooter.push(el)));
  const rest: El[] = [];
  walk(footer ? stripEl(tree, footer) : tree, (el) => void (pressable(el) && rest.push(el)));
  const ends = inFooter.slice(0, MAX_OPTIONS);
  const buttons = [...rest.slice(0, MAX_OPTIONS - ends.length), ...ends];
  return {
    title,
    text,
    monospace: !!find(tree, (el) => el.type === "pre" || el.type === "code"),
    labels: buttons.map((b) => shortLabel(toText(b.props.children) || b.props["aria-label"], "OK", 21)),
    buttons,
  };
}

const sameSheet = (a: Sheet, b: Sheet) =>
  a.title === b.title && a.text === b.text && JSON.stringify(a.labels) === JSON.stringify(b.labels);

/**
 * Shows what a modal renders as a sheet. A pick that only changes what the modal shows (a format
 * picker, a tab) shows the sheet again with the change, as Discord keeps a modal open until it
 * closes itself; any other pick, or dismissing the sheet, closes it.
 */
export function openModal(render: (props: Props) => unknown, _options?: unknown): string {
  const key = `modal-${++modalSeq}`;
  let changed = false;
  const h = new HookHost(() => {
    changed = true;
  });
  let closed = false;
  const onClose = () => {
    if (closed) return;
    closed = true;
    openModals.delete(key);
    h.dispose();
  };
  openModals.set(key, onClose);
  const draw = (): Sheet | null => {
    try {
      return sheetOf(h.render(() => resolve(createElement(render as never, { transitionState: 1, onClose }), h, "modal")));
    } catch (e) {
      warnOnce("a modal failed to render", e);
      onClose();
      return null;
    }
  };
  const show = (sheet: Sheet) => {
    void phoenix.ui
      .showSheet({ title: sheet.title || undefined, text: sheet.text, monospace: sheet.monospace, options: sheet.labels })
      .then((i) => {
        if (closed) return;
        const button = i >= 0 ? sheet.buttons[i] : undefined;
        if (!button) return onClose();
        changed = false;
        try {
          (button.props.onClick as (e: unknown) => unknown)({ preventDefault() {}, stopPropagation() {} });
        } catch (e) {
          phoenix.log.error("[modal] button failed:", String(e));
        }
        // A state change reaches the host one microtask after the click; this runs after it.
        void Promise.resolve().then(() => {
          if (closed) return;
          if (!changed) return onClose();
          const next = draw();
          if (!next) return;
          if (sameSheet(next, sheet)) return onClose();
          show(next);
        });
      });
  };
  const first = draw();
  if (first) show(first);
  return key;
}

function stripEl(tree: unknown, drop: El): unknown {
  if (tree === drop) return null;
  if (Array.isArray(tree)) return tree.map((t) => stripEl(t, drop));
  if (isEl(tree)) return { ...tree, props: { ...tree.props, children: stripEl(tree.props.children, drop) } };
  return tree;
}

export function closeModal(key?: string) {
  if (key) openModals.get(key)?.();
}
export function closeAllModals() {
  for (const close of [...openModals.values()]) close();
}
export function openModalLazy(load: () => Promise<(props: Props) => unknown>) {
  return load().then((render) => openModal(render));
}

type Action = { text?: unknown; onClick?: unknown; disabled?: unknown };

/** Discord's newer Modal component: a title, its content, and `actions` as footer buttons. */
function ModalComponent(props: Props) {
  const { title, subtitle, actions, children } = props ?? {};
  const buttons = (Array.isArray(actions) ? (actions as unknown[]) : [])
    .filter((a): a is Action => !!a && typeof a === "object")
    .map((a, i) => createElement(Button, { key: `action-${i}`, onClick: a.onClick, disabled: a.disabled }, a.text as never));
  return createElement(
    ModalRoot,
    null,
    title ? createElement(ModalHeader, null, createElement("h1", null, title as never)) : null,
    subtitle ? createElement("p", null, subtitle as never) : null,
    createElement(ModalContent, null, children as never),
    buttons.length ? createElement(ModalFooter, null, buttons as never) : null,
  );
}

export const Modal = Object.assign(ModalComponent, {
  ModalRoot,
  ModalHeader,
  ModalContent,
  ModalFooter,
  ModalCloseButton,
  ModalSize,
  ModalTransitionState,
  openModal,
  closeModal,
  closeAllModals,
  openModalLazy,
});

// Bits of @components that only make sense in Equicord's own settings pages.
export const Margins = new Proxy({} as Record<string, string>, {
  get: (_t, k) => (typeof k === "string" ? "" : undefined),
});
export const ErrorBoundary = Object.assign(
  function ErrorBoundary(props: Props) {
    return (props?.children ?? null) as never;
  },
  { wrap: <T>(c: T) => c },
);
