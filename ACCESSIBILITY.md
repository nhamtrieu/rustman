# Accessibility

Rustman should be usable by everyone who works with APIs. This page says what
works today, what does not, and how to tell us about a barrier.

## Commitment

We treat accessibility problems as bugs. A barrier that stops someone from
sending a request, reading a response or managing collections is given the
same priority as a crash.

## Supported environments

Rustman is a native desktop app built with [egui](https://github.com/emilk/egui):

- Linux (X11 and Wayland), macOS 11 or later, Windows 10 or later.
- egui exposes its widgets to the platform accessibility APIs through
  [AccessKit](https://github.com/AccessKit/accesskit) (UI Automation on
  Windows, NSAccessibility on macOS, AT-SPI on Linux).

## What works

- **Keyboard**: the main actions have shortcuts (send, save, new / close tab,
  import, toggle sidebar, console and terminal; see the README). Text fields
  and the integrated terminal take full keyboard input.
- **Zoom**: Ctrl + / Ctrl - / Ctrl 0 scale the whole interface from 50% to
  300%, and the zoom level is remembered.
- **Themes**: light and dark themes.
- **Command line**: `rustman run` runs collections without the graphical
  interface, with plain-text, JSON and JUnit output.

## Known limitations

- Many controls are drawn by Rustman itself (tabs, toggles, the key/value
  table, the code and response viewers). They may not report a name or role to
  screen readers, and not all of them can be reached with Tab.
- Rustman has not yet been tested with screen readers (NVDA, JAWS, VoiceOver,
  Orca).
- Some actions are only available with the mouse, for example context menus
  in the sidebar and moving requests and folders by drag-and-drop.
- There is no high-contrast theme, and Rustman does not follow the system
  high-contrast or reduced-motion settings.
- Colour is used to show request methods and response status; the method name
  and status code are always shown as text too.

## Reporting a barrier

Open an [issue](https://github.com/nhamtrieu/rustman/issues/new/choose) with the
**Bug report** template and add "Accessibility" to the title. Please include:

- your OS and version, and any assistive technology you use (screen reader,
  magnifier, switch or voice control) with its version;
- what you were trying to do and what got in the way;
- what you expected to happen.

If you prefer not to report it publicly, contact the maintainer,
[nhamtrieu](https://github.com/nhamtrieu), through GitHub.
