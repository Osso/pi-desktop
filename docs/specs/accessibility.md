# Accessible names and presses

Screen readers and agents find and press Pi Desktop's elements over the platform's accessibility
interface (AT-SPI on Linux).

## Requirements

- Every clickable element has a role and a name. An icon-only button's name says what a press does.
- A row's name is its title. Its description has what the row shows beside the title, and a status
  that is shown only by colour (a session's "Working" or "Awaiting Input").
- Elements that fold report whether they are expanded. Rows, tabs and toggles report whether they
  are selected or on.
- A press does what a left click at the element's centre does. A press on a row behind a dialog does
  nothing.
- "Close image" closes the image viewer, although the image covers its centre.

## Limits

- gpui clicks the centre of an element also when it is scrolled out of view. Such a press can reach
  another element at that point, and AT-SPI still reports the row as showing. Compare the element's
  extents with those of its list before a press.
- Right-click menus, and links inside messages, cannot be opened by an accessible press.
- The image viewer closes on a press on anything behind it, as it does on a click there.

`tests/accessible-press.py` checks the list of names, a session row, an icon button and a row behind
a dialog.
