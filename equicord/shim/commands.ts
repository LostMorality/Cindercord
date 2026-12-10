// SPDX-License-Identifier: GPL-3.0-or-later
// @api/Commands -> phoenix.commands. Equicord passes parsed option arrays to execute();
// Phoenix passes one raw string, which parseArgs turns into those arrays (see there).

import { isThenable, replyOf, runSendHooks } from "./messageEvents";
import { reportUnsent, sendOrFail } from "./rest";
import { onCleanup, offCleanup } from "./runtime";
import { duringSend, noteChannel } from "./state";

export const enum ApplicationCommandOptionType {
  SUB_COMMAND = 1,
  SUB_COMMAND_GROUP = 2,
  STRING = 3,
  INTEGER = 4,
  BOOLEAN = 5,
  USER = 6,
  CHANNEL = 7,
  ROLE = 8,
  MENTIONABLE = 9,
  NUMBER = 10,
  ATTACHMENT = 11,
}
export const enum ApplicationCommandInputType {
  BUILT_IN = 0,
  BUILT_IN_TEXT = 1,
  BUILT_IN_INTEGRATION = 2,
  BOT = 3,
  PLACEHOLDER = 4,
}

export interface CommandOption {
  name: string;
  description?: string;
  type?: ApplicationCommandOptionType;
  required?: boolean;
  options?: CommandOption[];
}
export interface CommandArgument {
  name: string;
  type: ApplicationCommandOptionType;
  // Typed like Discord's: a boolean for BOOLEAN, a number for INTEGER/NUMBER, an id for
  // USER/CHANNEL/ROLE/MENTIONABLE, text otherwise.
  value: any;
  focused?: boolean;
  options?: CommandArgument[];
}
export interface CommandContext {
  channel: { id: string };
  guild?: { id: string };
}
export interface Command {
  name: string;
  description?: string;
  options?: CommandOption[];
  inputType?: ApplicationCommandInputType;
  execute(args: CommandArgument[], ctx: CommandContext): unknown;
  [k: string]: unknown;
}

export const OptionalMessageOption: CommandOption = {
  name: "message",
  description: "Message to send",
  type: ApplicationCommandOptionType.STRING,
  required: false,
};
export const RequiredMessageOption: CommandOption = {
  name: "message",
  description: "Message to send",
  type: ApplicationCommandOptionType.STRING,
  required: true,
};

export function findOption<T = string>(args: CommandArgument[], name: string, fallback?: T): T {
  const o = args.find((a) => a.name === name);
  return (o?.value as unknown as T) ?? (fallback as T);
}

const TRUE_WORDS = new Set(["true", "yes", "y", "on", "1", "enable", "enabled"]);
const FALSE_WORDS = new Set(["false", "no", "n", "off", "0", "disable", "disabled"]);

/** The typed value Discord would pass for `text`, or undefined when it is not one. */
function convert(type: ApplicationCommandOptionType | undefined, text: string): unknown {
  const t = text.trim();
  if (!t) return undefined;
  switch (type) {
    case ApplicationCommandOptionType.BOOLEAN: {
      const w = t.toLowerCase();
      return TRUE_WORDS.has(w) ? true : FALSE_WORDS.has(w) ? false : undefined;
    }
    case ApplicationCommandOptionType.INTEGER:
      return /^[+-]?\d+$/.test(t) ? Number(t) : undefined;
    case ApplicationCommandOptionType.NUMBER: {
      const n = Number(t.replace(",", "."));
      return Number.isFinite(n) ? n : undefined;
    }
    case ApplicationCommandOptionType.USER:
    case ApplicationCommandOptionType.CHANNEL:
    case ApplicationCommandOptionType.ROLE:
    case ApplicationCommandOptionType.MENTIONABLE:
      return /^(?:<(?:@[!&]?|#)(\d+)>|(\d+))$/.exec(t)?.slice(1).find(Boolean);
    case ApplicationCommandOptionType.ATTACHMENT:
      return undefined;
    default:
      return t;
  }
}

const isGroup = (o: CommandOption) =>
  o.type === ApplicationCommandOptionType.SUB_COMMAND || o.type === ApplicationCommandOptionType.SUB_COMMAND_GROUP;
const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** What the user typed that Discord's own option fields would not have let through. */
export interface ArgProblems {
  /** Required options with no value. */
  missing: CommandOption[];
  /** Options given a value that is not of their type, with that value. */
  bad: Array<{ option: CommandOption; text: string }>;
  /** Text that fits no option. */
  stray?: string;
  /** Subcommands to pick from, when none was named. */
  subs?: string[];
}
export interface Parsed {
  args: CommandArgument[];
  problems: ArgProblems;
}

const fits = (o: CommandOption, text: string) => convert(o.type, text) !== undefined;

/**
 * Discord's option list for what the user typed after `/name`. Options can be named
 * (`/cmd count:3 text:hello there`, as Discord's own chat bar shows them); text before the
 * first name, or all of it when none is named, goes to the first option not named that it
 * fits (`/cmd 3` fills an INTEGER option, `/cmd hello` the first STRING one). When that text
 * fits no option left, the `name:` words were part of the text (`/googlethat what does input:
 * mean`), so the whole text is read as unnamed. A subcommand is picked by its name as the
 * first word. An option the user did not give is left out, so findOption's fallback applies;
 * `problems` lists what Discord would have refused to send (a required option left out, a
 * value that is not its option's type).
 */
export function parseCommand(options: CommandOption[] | undefined, raw: string): Parsed {
  const problems: ArgProblems = { missing: [], bad: [] };
  const text = raw.trim();
  if (!options?.length) {
    return { args: text ? [{ name: "message", type: ApplicationCommandOptionType.STRING, value: text }] : [], problems };
  }
  if (options.every(isGroup)) {
    const [, word = "", rest = ""] = /^(\S*)\s*([\s\S]*)$/.exec(text) ?? [];
    const sub = options.find((o) => o.name.toLowerCase() === word.toLowerCase());
    if (!sub) {
      problems.subs = options.map((o) => o.name);
      return { args: [], problems };
    }
    const inner: Parsed = sub.options?.length ? parseCommand(sub.options, rest) : { args: [], problems };
    return { args: [{ name: sub.name, type: sub.type!, value: "", options: inner.args }], problems: inner.problems };
  }
  const named = new RegExp(`(?:^|\\s)(${options.map((o) => escape(o.name)).join("|")}):`, "gi");
  let marks = [...text.matchAll(named)];
  const optionOf = (m: RegExpMatchArray) => options.find((o) => o.name.toLowerCase() === m[1].toLowerCase())!;
  let head = marks.length ? text.slice(0, marks[0].index) : text;
  const placeable = (h: string, taken: Set<CommandOption>) => options.some((o) => !taken.has(o) && fits(o, h));
  if (marks.length && head.trim() && !placeable(head, new Set(marks.map(optionOf))) && placeable(text, new Set())) {
    marks = [];
    head = text;
  }
  const given = new Map<CommandOption, string>();
  marks.forEach((m, i) => {
    const start = m.index! + m[0].length;
    given.set(optionOf(m), text.slice(start, i + 1 < marks.length ? marks[i + 1].index : undefined));
  });
  if (head.trim()) {
    const free = options.find((o) => !given.has(o) && fits(o, head));
    if (free) given.set(free, head);
    else {
      // Not of any open option's type: the first open one is told it got a wrong value.
      const open = options.find((o) => !given.has(o));
      if (open) given.set(open, head);
      else problems.stray = head.trim();
    }
  }
  const args: CommandArgument[] = [];
  for (const o of options) {
    const typed = given.get(o)?.trim() ?? "";
    if (!typed) {
      if (o.required) problems.missing.push(o);
      continue;
    }
    const value = convert(o.type, typed);
    if (value === undefined) problems.bad.push({ option: o, text: typed });
    else args.push({ name: o.name, type: o.type ?? ApplicationCommandOptionType.STRING, value });
  }
  return { args, problems };
}

export function parseArgs(options: CommandOption[] | undefined, raw: string): CommandArgument[] {
  return parseCommand(options, raw).args;
}

// What a value for each option type looks like, in plain words.
function wants(type: ApplicationCommandOptionType | undefined): string {
  switch (type) {
    case ApplicationCommandOptionType.BOOLEAN:
      return "true or false";
    case ApplicationCommandOptionType.INTEGER:
      return "a whole number";
    case ApplicationCommandOptionType.NUMBER:
      return "a number";
    case ApplicationCommandOptionType.USER:
      return "a @mention or a user ID";
    case ApplicationCommandOptionType.CHANNEL:
      return "a #channel or a channel ID";
    case ApplicationCommandOptionType.ROLE:
      return "a role mention or a role ID";
    case ApplicationCommandOptionType.MENTIONABLE:
      return "a mention or an ID";
    case ApplicationCommandOptionType.ATTACHMENT:
      return "a file, which can't be added to commands here yet";
    default:
      return "some text";
  }
}

const clip = (text: string) => (text.length > 40 ? `${text.slice(0, 40)}...` : text);

/** Why the command was not run, for the local reply, or null when nothing is wrong. */
export function problemText(name: string, p: ArgProblems): string | null {
  if (p.subs?.length) return `/${name} needs one of these first: ${p.subs.join(", ")}. Type it like /${name} ${p.subs[0]}`;
  const bad = p.bad[0];
  if (bad) return `/${name}: "${clip(bad.text)}" doesn't work for ${bad.option.name}. It needs ${wants(bad.option.type)}.`;
  if (p.missing.length) {
    const first = p.missing[0];
    const sample = first.type === ApplicationCommandOptionType.ATTACHMENT ? "" : ` Type it like /${name} ${first.name}: ...`;
    return `/${name} needs ${p.missing.map((o) => o.name).join(", ")}, so nothing was sent.${sample}`;
  }
  if (p.stray) return `/${name}: couldn't tell what "${clip(p.stray)}" is for, so nothing was sent.`;
  return null;
}

// Local "Clyde" style reply shown only on this device.
export function sendBotMessage(channelId: string, message: { content: string; author?: { username?: string } }) {
  const id = phoenix.messages.addLocal(channelId, message.content, {
    author: message.author?.username ?? "Clyde",
  });
  return { id, channel_id: channelId, content: message.content };
}

// Equicord commands return void (they call sendMessage/sendBotMessage themselves) or
// { content } / a string, sync or from a promise.
function outgoing(result: unknown): string | undefined {
  if (typeof result === "string") return result;
  if (result && typeof result === "object" && "content" in result) {
    const content = (result as { content: unknown }).content;
    return content == null ? undefined : String(content);
  }
  return undefined;
}

// Equicord posts a local bot message when a command fails, so the user knows why nothing went out.
function reportFailure(name: string, channelId: string, error: unknown) {
  const reason = error instanceof Error ? error.message : String(error);
  phoenix.log.error(`[Commands] /${name} failed:`, reason);
  if (!channelId) return;
  try {
    sendBotMessage(channelId, { content: `/${name} ran into an error, so nothing was sent: ${reason.slice(0, 200)}` });
  } catch (e) {
    phoenix.log.error(`[Commands] /${name}: could not show the error:`, String(e));
  }
}

// pu cancels the send while the promise runs; its reply goes out once it settles, through every
// plugin's send hooks like a reply returned right away. `sends` is false for commands whose
// return value Discord never sends (see sendsReply).
async function finishLater(name: string, channelId: string, pending: PromiseLike<unknown>, sends: boolean) {
  let text: string | undefined;
  try {
    text = outgoing(await pending);
  } catch (e) {
    reportFailure(name, channelId, e);
    return;
  }
  if (!text || !sends) return;
  if (!channelId) {
    phoenix.log.warn(`[Commands] /${name}: reply dropped, no open channel`);
    return;
  }
  const content = runSendHooks(text, channelId, false);
  if (!content) return;
  try {
    await sendOrFail(channelId, content);
  } catch (e) {
    reportUnsent(channelId, content, e);
  }
}

// Equicord sends what execute returns only for BUILT_IN_TEXT commands (the default); for the
// others it is ignored, often the local reply sendBotMessage hands back.
function sendsReply(cmd: Command): boolean {
  return (cmd.inputType ?? ApplicationCommandInputType.BUILT_IN_TEXT) === ApplicationCommandInputType.BUILT_IN_TEXT;
}

// Live commands by name, so unregisterCommand can drop one while the plugin runs
// (CustomCommands deletes a tag's command this way).
const live = new Map<string, () => void>();

export function registerCommand(cmd: Command, _pluginName?: string) {
  live.get(cmd.name)?.();
  const native = phoenix.commands.register({
    name: cmd.name,
    description: cmd.description ?? "",
    execute: (raw, ctx) => {
      const channelId = ctx.channelId ?? "";
      // Typed in the open channel's message box.
      noteChannel(channelId || null);
      const cctx: CommandContext = { channel: { id: channelId } };
      phoenix.log.info(`[Commands] /${cmd.name} ran`);
      // Discord's option fields refuse these before the command runs.
      const { args, problems } = parseCommand(cmd.options, raw);
      const refused = problemText(cmd.name, problems);
      if (refused) {
        phoenix.log.info(`[Commands] /${cmd.name} not run: its options were not filled in right`);
        if (channelId) {
          try {
            sendBotMessage(channelId, { content: refused });
          } catch (e) {
            phoenix.log.error(`[Commands] /${cmd.name}: could not say why:`, String(e));
          }
        }
        return undefined;
      }
      // A command typed in a reply answers that message, as it would on Equicord
      // (PendingReplyStore); one picked from Discord's list has no reply we can see.
      const reply = channelId && ctx.replyBody ? replyOf(channelId, ctx.replyBody as Record<string, unknown>) : null;
      let result: unknown;
      try {
        result = duringSend(channelId, reply, () => cmd.execute(args, cctx));
      } catch (e) {
        reportFailure(cmd.name, channelId, e);
        return undefined;
      }
      const sends = sendsReply(cmd);
      if (isThenable(result)) {
        void finishLater(cmd.name, channelId, result, sends);
        return undefined;
      }
      if (!sends) return undefined;
      if (typeof result === "string") return result;
      const text = outgoing(result);
      return text === undefined ? undefined : { content: text };
    },
  });
  const remove = () => {
    if (live.get(cmd.name) === remove) live.delete(cmd.name);
    offCleanup(remove);
    native();
  };
  live.set(cmd.name, remove);
  onCleanup(remove);
  return remove;
}

export function unregisterCommand(name: string) {
  live.get(name)?.();
}

export default { registerCommand, unregisterCommand, findOption, sendBotMessage, parseArgs, parseCommand };
