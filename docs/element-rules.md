# Element rules

## Theme folders and ZIPs

In **Themes**, open the themes folder and put a folder such as `Dawn` inside it.
Use `Dawn/theme.css` or `Dawn/theme.json`. The picker also lists `main.css`,
`index.css`, `*.theme.css` and `*.theme.json` in that folder. Standalone
`*.theme.css` and `*.theme.json` files still work at the top level.
On desktop, `url("fonts/Display.ttf")` in `Dawn/theme.css` loads
`Dawn/fonts/Display.ttf`. `@import "parts/palette.css";` at the top of
`Dawn/theme.css` adds `Dawn/parts/palette.css`, up to 4 MiB.

On desktop and mobile, import a ZIP from a file or link. Put the theme files
together at the archive root or inside one folder. Sunbird copies them and
their CSS files, TTF, OTF and TTC fonts and PNG, JPEG, WebP and GIF images and MP4 and WebM videos into a new folder.
Importing again keeps both copies. ZIP imports receive no automatic updates.
The limits
are 256 entries, 32 MiB compressed, 64 MiB extracted and 16 MiB per theme file.

## Styling elements

A `.theme.css` can style Discord's elements as well as set its color tokens. Rules whose selectors name elements sit in the same file as the `:root` tokens:

```css
:root { --background-base-low: #16181d; --panel: #16181d; --line: #53607933; }

#sidebar-nav, #user-panels { background: var(--panel); border: 1px solid var(--line); border-radius: 16px; }
#sidebar-nav:hover { border-color: #46aec5; }
#user-panels > div:nth-child(1) { display: none; }
```

The token reader takes `:root`, `.theme-dark`, `.theme-light` and `@media (prefers-color-scheme)` as before, one inside another too, and a variable outside every block as `:root`'s; everything else is an element rule. Element rules inside those blocks apply in their mode as the tokens do (`.theme-light { #sidebar-nav { background: #f2f3f5; } }`), and `var()` reads that mode's variables, with CSS's fallback. A variable the theme leaves unset has the value Discord's own stylesheet gives it, so `var(--background-base-low)` works as it does on the web. A window picture may be `--background-image`, `--app-bg` or the `background` of `body` or `:root`. Quick CSS is read after the theme as if it were the theme's last lines: its variables reach the theme's rules, the theme's reach its own, and its rules come last. A plugin can add element rules of its own with `appearance.element-rules`: they come after all of these, whatever theme shows, read its variables, color no tokens and leave with the plugin. `@shader background` is left to shader-background. A variable whose name is no Mana token (`--panel`) is the theme's own; a palette alias such as `--bg-4` expands into tokens, so a theme keeps its own names apart from those.

Phoenix has no DOM. While Discord lays out an element, its window holds the stack of element IDs from the root down to it; that stack, with a level for each container without an ID, is the element's path, and selectors match it as CSS matches a DOM path. IDs (`#dm-list`) are strings Discord's engineers wrote and work like classes; component type names (`Avatar`) work like tag names. A rule is written into the element's style each frame, before Discord lays it out. Rules apply in file order and a later one wins; there is no specificity.

Property and at-rule names are read in any case, IDs, type names and font families as written. A theme has up to 4096 rules in each mode, one for each selector and one more for each `color` a container or `svg` rule passes to its text or icons, their blocks up to 65536 properties together, and a selector up to 1024 bytes; it reports its first 100 problems in each mode.

A mistake costs what it costs in CSS: the declaration, rule or at-rule is left out and the rest loads. What is over a limit is left out the same way. Each is logged as `element rules: <file>: line <n>: <why>`. A test in `crates/themes/src/elements/mod.rs` holds the tables below to the reader.

### The people in a call

A call fills each person's tile with the colors of their avatar. The tiles are `#tile` in `#video-grid-tiles`, in the call and in its popped-out window, so one rule gives them all the same background:

```css
#video-grid-tiles #tile { background: #000000; }
```

## Finding IDs

The debug shell records the IDs of the containers Discord lays out, and DevTools' Elements tab shows them as a tree. `POST /themes/elements` with `{"record": true}` starts a recording and `{"record": false}` stops it, keeping what it saw; `"reset": true` forgets that. `GET /themes/elements` lists each ID path seen (`path`, the IDs from the window's root down, the container's own last as `id`) with how many times it was laid out, most often first, up to 4096 of them. `POST /themes/elements/light` with `{"path": [...]}` paints every container laid out at that path red until `{"path": null}`. Both put in the container layout hook element rules use, on the platforms they run on, and only while they last; `supported` is `false` where that hook is not there. IDs are Discord's and can change with an update.

A container without an ID is a level too and the recording leaves it out, so where `A > B` finds nothing, try `A B`. A box is painted, and so recorded, only once it has a background or a border: a `::box` gradient or shadow on a see-through container needs a `background` on the container first.

## Selectors

| Selector | Read | |
|---|---|---|
| `#dm-list #dm` | yes | an ID anywhere under another |
| `#app-body > #sidebar-nav` | yes | directly under: a container or component between them is a level |
| `#a, #b` | yes | |
| `#a #\{\}` | yes | a `\` takes the next character as part of the ID, so `#\{\}` is the ID `{}`; a hex escape such as `\7B` is refused |
| `#chat-row-*`, `#list > * > #row` | yes | `*` in a name is any run of characters, and alone any name; `div` is any container |
| `Avatar > div`, `mana_gpui::components::avatar::Avatar > div` | yes | a type name by its last part or whole, never the last part |
| `div`, `div[id]`, `div:not([id])` | yes | any container, one with an ID, one without |
| `#x:nth-child(2)`, `#x:first-child`, `#x:nth-last-child(2)`, `#x:nth-child(odd)` | yes | every child counts but an added `::before` or `::after`; each row of a scrolling list is a first child; only a container that is itself one of the children has a place, not an `svg`, a `node` or a container a component renders |
| `#x:not(:first-child)` | yes | one part inside |
| `#a > div:height(24dpx)`, `#x:height(100%)` | yes | a container Discord gave this height, for telling containers without an ID apart: whole `dpx`, or `100%` |
| `#a > node:width(72dpx)`, `#a > node:not(:width(72dpx))` | yes | a layout box Discord gave this width, before any rule changed it, for telling boxes under one container apart: whole `dpx`, on a `node` alone |
| `#x:hover` | yes | at the very end, on a container with an ID |
| `#x svg`, `#x > node` | yes | an icon, a layout box that is no container |
| `#x::text`, `#x::icon`, `#x::image`, `#x::box`, `#x::after`, `#x::before` | yes | what `#x` paints, and elements added first and last among its children |
| `*`, `body`, `#app-mount` | no | the token reader's, like `:root`: they hold variables and rules, and a property in them does nothing |
| `Avatar` | no | a type name is never what a rule styles |
| `dm-list` | no | an ID is written `#dm-list` |
| `.sidebar_5e434`, `[class*="sidebar_"]` | yes | a class of the web client that names one surface, see [Web class names](#web-class-names) |
| `.dm` | no | there are no other classes |
| `div#x` | no | an ID stands alone |
| `#a + #b`, `#a ~ #b` | no | a path holds ancestors, not siblings |
| `#a img` | no | the images an element paints are `#a::image` |
| `#a:focus`, `#a:active` | no | `:hover` is the one state |
| `#x > div:hover`, `#x svg:hover` | no | `:hover` goes on a container with an ID |
| `#a:nth-child(2n+1)` | no | a position is a number, `odd` or `even` |
| `#a:not(#b, #c)` | no | `:not(#b):not(#c)` |
| `div:nth-child(2)::text` | no | what is painted is found by names alone |

## Web class names

A theme for Discord's web client names its elements by a word and a hash that changes with each build (`.sidebar_5e434`), or by the word alone (`[class^="sidebar_"]`, `[class*="sidebar_"]`). The words that name one surface are read as the element that stands for it:

| Web class | Element |
|---|---|
| `sidebar_` | `#sidebar-nav` |
| `sidebarList_` | `#sidebar-nav > #channels` |
| `privateChannels_` | `#dm-list-box` |
| `panels_` | `#user-panels-host::before` |
| `guilds_` | `#rail-nav > #rail` |
| `chat_`, `chatContent_` | `#chat-pane` |
| `channelTextArea_` | `#composer-area > div:not([id]):not(:nth-child(3))` |
| `membersWrap_`, `members_` | `#member-list-aside` |
| `title_` together with `themed_` | `#channel-header` |
| `member_` | `#member` |
| `newMessagesBar_` | `#new-messages-bar-controls::box` |
| `nowPlayingColumn_` | `#friends-active-now` |
| `peopleColumn_` | `#friends-tab-panel` |
| `numberBadge_` | `#server-button-badge` |
| `circleIconButton_` | `#server-button-tile*::icon` |

Some words name a part of a surface that the web gives its own element and Phoenix draws as plain boxes, text and icons:

| Web class | What it stands for |
|---|---|
| `leading_`, `wrapper_`, `scrollableContainer_`, `blobContainer_` | the title bar, the server list, the message box and a server's icon |
| `name_`, `icon_`, `addButtonIcon_` in a category, `membersGroup_` | the headings of the channel and member lists |
| `link_`, `item_`, `guildSeparator_` | a channel, a server's pill and the line between the servers |
| `link_TNyK-N` in a hovered `wrapper_`, or in one with `modeSelected_`, and its `::before` | the fill of a channel under the pointer, and of the open one |
| `interactive_zln_tS`, with `:hover` or `interactiveSelected_`, and its `::before` | the same in the list of direct messages, with Friends and the rows below it |
| `privateChannelsHeaderContainer_`, `headerText_Bce46W` or a `headerText_` in the first, and its `::before` and `::after` | the heading over the direct messages and the lines beside it |
| `layout_`, `childContainer_` in a hovered `member_` | the fill of a member under the pointer |
| `menu_`, `item_:hover`, `colorDanger_`, `autocomplete_`, `tooltip_`, `dialog_`, `userProfileOuter_`, `[role="menu"]`, `[role="tooltip"]` | what opens over the window |
| `modal_` with `navScroller_` in it, and `nav_`, `contentHeader_`, `sectionLabel_` and `item_` of a `sectionList_` in that; `sectionLabel_cR4ic2`, `label_cR4ic2` and `item_xyJHva` anywhere | the settings window, its list, header, headings with the lines beside them, and rows |
| `root__KoJTP`, `container_dvN-MP` | the outline of the settings window and of any dialog |
| `button_F7qvhY`, `vc-btn-primary` | the corners of Discord's buttons, and of the filled ones on Cindercord's pages |
| `primary_F7qvhY`, `secondary_F7qvhY`, `critical-primary_F7qvhY`, with `:hover` | the fill, the corners and the border color of one kind of Discord's buttons |
| `mentioned_`, `mentioned_::before`, `message_:hover`, `mention`, `wrapper_NDaLCQ`, `code`, `pre code`, `code.inline`, `blockquoteDivider_`, `reaction_`, `reactionMe_` | what a message holds: background, border and shadow |
| `user-profile-modal::before`, `user-profile-modal-v2::before`, `user-profile-popout::before`, `outer_P1YEjQ` and `outer_rmCN9_` in it | the picture behind a profile, in its own window or beside a name, the color over it, and the card at the left of the window |
| `--selected-tab-item-color` on `.top_ .item_.selected_` | the line under an open tab |
| `markup_` with `anchor_` in it | the color of links in messages |
| `::-webkit-scrollbar-thumb` | the scrollbars of the server list and the chat |
| `vc-channeltabs-tab`, `vc-channeltabs-tab-selected` | the tabs of ChannelTabs |

A part takes the properties its element can show and leaves the others out without a word. A class with a hash no current build of Discord's web client uses does nothing, as there.

Such a rule brings its background color, borders and corners. The rest of it is the layout of the web's boxes and is left out without a word. In front may stand other classes of the table and what holds the whole window (`.visual-refresh .sidebar_5e434`); `.theme-dark` or `.theme-light` there decides the mode, and `.theme-darker` or `.theme-midnight` fills in for a missing `.theme-dark`. At the end may stand `:hover`, on an element whose selector ends in its ID. `circleIconButton_` is the tile behind a plugin's button in the server list: its background is the tile's color, and `:hover` (also with `:not(.disabled_…)`) and `.selected_…` at its end are the tile in those states. A selector with any other class, or with `::before`, is left out. In a list with a class of the table only it is, in any other the whole list is.

## Properties

| Declaration | Read | |
|---|---|---|
| `background: #16181d`, `background: rgb(22 24 29 / 50%)` | yes | any color the token reader reads |
| `background: linear-gradient(90deg, #111, #222)` | yes | two colors, on `::box` up to three, in order |
| `background-over: #ffffff10` | yes | on `::box`, a color laid over the background Discord set; on `::before` and `::after`, one laid over their picture |
| `background-tint: #ffffff20` | yes | the color of a solid background Discord set itself, its alpha times the tint's, whatever rules set before: the hover and selection fills Discord's components draw keep their states and fades. On a container or `::box` |
| `background-image: url("sky.jpg")` | yes | on a container: a PNG, JPEG, WebP or GIF of up to 32 MiB in the theme's folder, drawn under what is inside the container and over its own background, covering it like `background-size: cover`. `#workspace` is the whole window; make the surfaces over it translucent. A GIF plays at its own speed and is left out when its frames take over 256 MiB decoded (4 bytes a pixel: 130 frames of 960x540). An MP4, or on Windows a WebM, of any size plays in a loop without sound, decoded as Discord decodes the videos in messages; `border-radius` doesn't round it, and Discord builds before 2.0.101989 leave it out. On Windows and Linux on x86-64 |
| `background-image: url(sky.jpg)` | no | one quoted `url()` |
| `color: #fff` | yes | on a container, also the text painted inside it, unless its `:hover` sets a color; on `svg`, the icon |
| `brand-color: #d6334a` | yes | on `::icon`, for an icon Discord paints in its brand color only |
| `border: 2px solid #333`, `border-left: 3px solid rgb(83, 96, 121)` | yes | solid only, and one color for all four sides |
| `border: none`, `border-top: 0`, `border-style: none` | yes | sets the width to 0, which a later `border-style: solid` does not bring back |
| `border-color: #333`, `border-top-width: 0`, `border-width: 1px 0` | yes | |
| `border-radius: 16px`, `border-top-left-radius: 0` | yes | |
| `box-shadow: 0 0 14px #fff`, `box-shadow: inset 0 -2px 0 red, 0 1px 0 #333` | yes | on a `::box` that has a fill; its lengths are `dpx` |
| `padding: 4px 8px`, `margin-right: 12px`, `inset: 0`, `top: 100%` | yes | one to four values; a percentage is of the parent |
| `padding-inline: 4px 8px`, `margin-block: 2px`, `inset-inline: 0`, `border-block-width: 1px` | yes | two opposite sides, start then end |
| `padding-inline-start: 4px`, `inset-block-end: 0`, `border-inline-end-width: 1px` | yes | one side, as for left-to-right text |
| `width: 49px`, `height: 50%`, `min-width: 0`, `max-height: 10px`, `gap: 12px` | yes | |
| `position: absolute` | yes | `absolute` or `relative` |
| `display: none` | yes | a `node` is taken out of its parent and put far outside the window instead |
| `display: flex` | yes | lays a box's children out in a row |
| `flex-direction: column`, `align-items: center`, `align-self: flex-end`, `justify-content: space-between` | yes | on a container, with CSS's keywords |
| `align-items: middle` | no | |
| `flex-wrap: wrap` | yes | on a container: `nowrap`, `wrap` or `wrap-reverse` |
| `flex-grow: 1`, `flex-shrink: 0` | yes | on a container, a number from 0 to 1000; `flex-grow` on a build whose style has it |
| `row-gap: 4px`, `column-gap: 8px`, `gap: 4px 8px` | yes | `gap`'s two values are the row gap, then the column gap |
| `opacity: 0.5` | yes | |
| `opacity: 50%` | no | a number from 0 to 1 |
| `overflow: visible` | yes | `visible`, `clip` or `hidden` |
| `overflow-x: hidden`, `overflow-y: clip`, `overflow: hidden visible` | yes | `overflow`'s two values are x, then y |
| `overflow: scroll` | no | |
| `text-shadow: 0 0 8px #fff`, `filter: drop-shadow(0 0 3px red)` | yes | on `::before` and `::after`, around their text or picture; its lengths are `dpx` |
| `background-position: 77% 42%`, `filter: brightness(0.5) blur(8px)` | yes | on `::before` and `::after`, where their picture lies in its box, in keywords or shares as after the `url()` of a `background` too, and what it is drawn through: `brightness()`, `saturate()` and `blur()`; a picture on the web is drawn as it is |
| `filter: blur(5px) brightness(30%)` | yes | `blur()` and `brightness()` on `::text` and `::image` too, eased over 200ms, on Windows and Linux only; off while what is around them paints with a whole percent of opacity, so `#x { opacity: 0.998 }` with `#x:hover { opacity: 1 }` shows it under the pointer |
| `letter-spacing: 0.5px`, `letter-spacing: normal`, `text-transform: uppercase` | yes | on a container, for the text in it, on `::text`, and on `::before` and `::after` |
| `join: before`, `join: text` | yes | on `::after`, goes inside the `::before`, after its text; on either, goes beside the element's own text and fills the room its other children leave |
| `join: after` | no | |
| `content: "chat"`, `content: ""` | yes | on `::before` and `::after`, which are added only with one: up to 200 bytes, in `#x`'s font and color unless they set their own |
| `font-family: "DM Mono"`, `font-family: Figtree, sans-serif`, `font-size: 16px`, `font-size: 20dpx`, `font-weight: 500`, `line-height: 16px` | yes | on `::before` and `::after`, their text; on a container or `::text` `font-weight` reaches the text in it and the others don't, as Discord's text brings its own font, so change a family everywhere with `@font-face` |
| `line-height: 1.5` | no | write px |
| `color: #fff !important` | yes | applies after every rule without it; a `:hover` rule still shows while hovered |
| `width: calc(100% / 3)`, `padding: calc((4px + 2px) * 2)` | yes | when it comes down to one unit |
| `width: calc(100% - 12px)` | no | the layout engine takes one length, not a sum of two units |
| `width: 12` | no | a length has a unit; `0` alone does not need one |
| `border-width: 1dpx` | yes | a pixel at any zoom, for hairlines |
| `app-region: drag`, `-webkit-app-region: no-drag` | yes | on a container: a press on it moves Discord's window and a double click maximizes or restores it, as on a title bar, unless the press is on a container inside it that is `no-drag`. Discord's buttons are not `no-drag` by themselves: `#channel-header Clickable > div { app-region: no-drag; }`. Windows only; read and without effect elsewhere |
| `app-region: none` | no | |
| `colour: #fff` | no | unknown property |

A `url()` of a picture works in two more places. `content: url("star.png")`, or `background` or `background-image` with one, on a `::before` or `::after` draws the picture in it, as large as its `width` and `height`; and `display: none` on `::image` hides a picture Discord paints, which leaves room for one of the theme's own. On `::box`, `width` and `height` change the painted box alone and move nothing around it.

Lengths are pixels at 100% zoom: `px` are written as rems, a 16th of one, which Discord's zoom scales as it scales its own sizes; `dpx` are not.

## Built-in rules

A theme written for the web client finds some of the web's own look in place, under its own rules, which win:

- The window buttons have the grey they have there, the page has no line above it, and the channel list has no border of its own.
- ClearVision's `--background-shading` is laid once over the whole window, and `--main-color` stands for Discord's brand color.
- Blur behind a surface is not drawn, so a see-through settings window that asks for it is made darker to stay readable.
- A `::before` or `::after` of the page's background layer or of `body`, `position: fixed` with a picture, is drawn over the wallpaper and under Discord. An `infinite` animation changes it by its `@keyframes`: `opacity` and `transform: scale()`. The picture's `background-size` is `cover`, `contain` or `100% 100%`.
- The "Dark look" setting such a theme gets picks which of Discord's dark looks (Ash, Dark or Onyx) gives the variables the theme leaves unset.

IDs the host adds for its own drawing can be styled too: `#rail-separator`, `#sidebar-frame`, `#menu-item`, `#menu-item-danger` (their `::text` and `::icon` too), `#menu-scrollbar`, `#autocomplete` (the list over the message box), `#guild-tile-hover`, `#guild-tile-selected`, and for the tabs `#channel-tabs`, `#channel-tab`, `#channel-tab-hover`, `#channel-tab-selected`, `#channel-tab-close`, `#channel-tab-handle`, `#channel-tab-number`, `#channel-tab-mention`, `#channel-tab-unread`, `#channel-tabs-separator`, `#channel-tabs-scroller`, `#channel-tabs-new`, `#channel-tabs-new-hover`, `#channel-tabs-search`, `#channel-tabs-star`, `#channel-bookmark` and `#channel-tabs-edge`. `#layer-cover` is the plain fill Discord lays over the window behind its settings. What a message holds: `#message-mentioned`, `#message-mentioned-hover`, `#message-mentioned-bar`, `#message-hover`, `#message-mention`, `#message-mention-channel`, `#message-code-inline`, `#message-code-block`, `#message-quote`, `#message-reaction` and `#message-reaction-me`.

Some IDs tell the state of a box that has an ID of its own, whose rules still apply. They stand after it, with `::box`: `#dm-list-box #list-row-selected::box` is the open row of the direct messages and `#list-row-hover` the one under the pointer, both in `#channel-list-box` too; `#button-primary`, `#button-secondary` and `#button-critical-primary`, each also with `-hover`, are Discord's buttons. A state is known by the color of its token (`interactive-background-selected`, `interactive-background-hover`, `control-secondary-background-default` and so on), so give two states different colors there, or they are one.

A `box-shadow` on the header or the member list that is a hard line along one side (`0 1px 0 #333`) is drawn as that line, and `border: none` on the member list also takes the line beside it away.

## At-rules

| CSS | Read | |
|---|---|---|
| `@font-face { font-family: "Figtree"; src: url("fonts/Figtree.ttf"); }` | yes | a font file in the themes folder, for Discord's process only, on every platform, Windows too; the name is a family the file holds, or the face is left out with a warning naming what it holds; a file over 64 MiB is left out too |
| `@font-face { font-family: "gg sans"; src: url("fonts/Figtree.ttf"); }` | yes | one of Discord's families named for a file of one family stands for it |
| `@font-face { font-family: "X"; src: local("Y"); font-weight: 700; }` | no | that descriptor is left out and the face kept: the font's own weights and styles are used |
| `@font-face { font-family: "gg sans"; src: local("Figtree"); }` | yes | Discord's main or code family (`gg sans`, `ABC Ginto…`, `gg sans mono`) stands for another; a plugin's fonts win; left out when the family is one the theme brings in files, none read, and is not installed |
| `@import "palette.css";` | no | in a theme file by itself; a theme folder's file reads that folder's sheets, as [above](#theme-folders-and-zips) |
| `.theme-light { #x { gap: 4px; } }`, `@media (prefers-color-scheme: dark) { #x { gap: 4px; } }` | yes | in that mode only |
| `@media (min-width: 800px) { #x { gap: 4px; } }`, `@media (prefers-color-scheme: dark) and (min-width: 800px) { }` | no | `@media` is read for `prefers-color-scheme` only |
| `@layer base { }` | no | |

## Where rules are applied

| Rule ends in | Applied | Hook |
|---|---|---|
| a container (`#id`, `div`) | as the container is laid out, into its style or its hover style; `background-tint` only where Discord set a solid background | `Div`'s layout |
| `svg` | as an `Svg` is laid out, into its style; with no position in the selector, also its color as any icon is painted | `Svg`'s layout |
| `node` | into the style the box hands the layout engine | the layout request, which also reads the rem size painted `px` lengths follow |
| `::text`, `::icon`, `::image`, `::box` | as GPUI paints it, on a copy of the color, corners or quad; so `::text` takes a color, not a font; its letters are set apart as the container around them is laid out | `Window::paint_glyph`, `paint_svg`, `paint_image`, `paint_quad` |
| `::before`, `::after` | as the container is laid out: a container of their own put first and last among its children and styled as containers are, which GPUI lays out, paints and drops with it; `position: absolute` places one against the container, and `#x::text` and `#x::box` reach what it paints as they reach `#x`'s own | `Div`'s layout |
| `@font-face` | its file is read when the theme is applied and handed to GPUI's text system on Discord's UI thread; Discord's family is mapped as fonts are looked up | `TextSystem::add_fonts`, the font lookup |

What the hooks need is located as Discord starts, but a hook goes in only while a rule in effect needs it, put in and taken out as the theme is applied, on Discord's UI thread: a theme without element rules hooks nothing, and one with only `::text` rules hooks only `paint_glyph`. If a locator misses, a hook does not go in or one panics, element rules are off for the rest of the run: every hook comes out, the log and a banner say why, and the theme's tokens apply as before. Element rules run on macOS on Apple silicon, Linux on x86-64 and Windows on x86-64 only. macOS on Intel is not supported: there, as anywhere else, they stay off with a warning, and `@font-face`, which needs none of their hooks, still applies. An `svg` rule with a position in its selector reaches only GPUI's `Svg`, not Mana's own icon element or a Lottie icon.

## Updates

On desktop, **Auto-update themes** in **Sunbird → Themes** checks HTTPS links when Discord starts. It is on by default, takes whatever the link serves and leaves themes you edited alone. It works independently of **Auto-update Sunbird on launch**. Reinstall older themes from their links once so Sunbird can remember the source.

Raise `@version` with each release. Sunbird replaces a theme when what its link serves has changed and the local file is unchanged, whatever `@version` says. It keeps the user's `@param` choices and leaves separate fonts and images alone.
