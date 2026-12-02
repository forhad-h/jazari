// The always-on-top window jazari opens with P on macOS, run with `osascript -l JavaScript pin.js <status file>`.
// It shows the status file (first line as the title) and closes when the file stops being updated.
ObjC.import('Cocoa');
function run(argv) {
  const path = argv[0];
  const app = $.NSApplication.sharedApplication;
  app.setActivationPolicy(1);
  app.finishLaunching;
  // The window never gets smaller than the widest line and the most common set of lines in this
  // font (pin.rs sets the same two numbers: its longest line is under 60 characters, and one session with
  // the machine, jazari and context lines is 6 lines). Measured from the font, so it holds at any size.
  const MIN_COLS = 60, MIN_ROWS = 6;
  const font = $.NSFont.monospacedSystemFontOfSizeWeight(11, 0);
  const bold = $.NSFont.monospacedSystemFontOfSizeWeight(11, 0.4);
  const sample = $.NSMutableAttributedString.new;
  sample.mutableString.setString(Array(MIN_ROWS).fill('x'.repeat(MIN_COLS)).join('\n'));
  sample.addAttributeValueRange($.NSFontAttributeName, font, $.NSMakeRange(0, sample.length));
  // The label sits 10 points in from each side and 6 from the top and bottom, and its cell adds a
  // few points of its own, so the wider and taller margins below leave the text room.
  const minW = Math.ceil(sample.size.width) + 32, minH = Math.ceil(sample.size.height) + 16;
  const W = Math.max(420, minW), H = Math.max(120, minH);
  const vis = $.NSScreen.mainScreen.visibleFrame;
  const rect = $.NSMakeRect(vis.origin.x + vis.size.width - W - 16, vis.origin.y + vis.size.height - H - 16, W, H);
  // Titled, closable, resizable, utility and non-activating, so clicking it leaves focus where it was.
  const style = 1 | 2 | 8 | 16 | 128;
  const win = $.NSPanel.alloc.initWithContentRectStyleMaskBackingDefer(rect, style, 2, false);
  win.title = 'jazari';
  win.contentMinSize = $.NSMakeSize(minW, minH);
  win.level = 3;
  win.collectionBehavior = 1 | 256;
  win.hidesOnDeactivate = false;
  win.releasedWhenClosed = false;
  const label = $.NSTextField.alloc.initWithFrame($.NSMakeRect(10, 6, W - 20, H - 12));
  label.editable = false; label.selectable = false; label.bordered = false; label.drawsBackground = false;
  label.font = font;
  // Each session row ends with its status, colored as on the dashboard.
  const colors = {
    APPROVE: [$.NSColor.systemYellowColor, bold],
    QUESTION: [$.NSColor.systemPurpleColor, bold],
    ERROR: [$.NSColor.systemRedColor, bold],
    ACTIVE: [$.NSColor.systemGreenColor, font],
    IDLE: [$.NSColor.systemBlueColor, font],
  };
  const levels = { ok: $.NSColor.systemGreenColor, warn: $.NSColor.systemYellowColor, crit: $.NSColor.systemRedColor };
  const styled = (marked) => {
    // Gauge rows, such as `[ok]ctx 18%[/] · 795.5k left · [warn]5h 64%[/] ↻2:10pm`, can be on any
    // line. Their marked parts show bold in their level's color, and the rest of those lines is dimmed.
    const gauges = [], dims = [];
    const plainLines = [];
    let offset = 0;
    for (const line of marked.split('\n')) {
      let plain = '';
      if (/\[(ok|warn|crit)\]/.test(line)) {
        for (const part of line.split(/(\[(?:ok|warn|crit)\].*?\[\/\])/)) {
          const m = part.match(/^\[(ok|warn|crit)\](.*)\[\/\]$/);
          if (m) { gauges.push([offset + plain.length, m[2].length, levels[m[1]]]); plain += m[2]; } else plain += part;
        }
        dims.push([offset, plain.length]);
      } else plain = line;
      plainLines.push(plain);
      offset += plain.length + 1;
    }
    const body = plainLines.join('\n');
    const out = $.NSMutableAttributedString.new;
    out.mutableString.setString(body);
    const all = $.NSMakeRange(0, body.length);
    out.addAttributeValueRange($.NSFontAttributeName, font, all);
    out.addAttributeValueRange($.NSForegroundColorAttributeName, $.NSColor.labelColor, all);
    for (const [at, len] of dims) out.addAttributeValueRange($.NSForegroundColorAttributeName, $.NSColor.secondaryLabelColor, $.NSMakeRange(at, len));
    for (const [at, len, color] of gauges) {
      out.addAttributeValueRange($.NSForegroundColorAttributeName, color, $.NSMakeRange(at, len));
      out.addAttributeValueRange($.NSFontAttributeName, bold, $.NSMakeRange(at, len));
    }
    let at = 0;
    for (const line of body.split('\n')) {
      const m = line.match(/([A-Z]+) \S+$/);
      const c = m && colors[m[1]];
      if (c) {
        const range = $.NSMakeRange(at + m.index, line.length - m.index);
        out.addAttributeValueRange($.NSForegroundColorAttributeName, c[0], range);
        out.addAttributeValueRange($.NSFontAttributeName, c[1], range);
      }
      at += line.length + 1;
    }
    return out;
  };
  // The label keeps its distance from the top and follows the window's width.
  label.autoresizingMask = 2 | 8;
  label.lineBreakMode = 4;
  win.contentView.addSubview(label);
  win.orderFrontRegardless;
  const fm = $.NSFileManager.defaultManager;
  let last = '';
  while (true) {
    const attrs = fm.attributesOfItemAtPathError(path, null);
    if (attrs.isNil()) break;
    const age = -attrs.fileModificationDate.timeIntervalSinceNow;
    if (age > 15) break;
    const text = ObjC.unwrap($.NSString.stringWithContentsOfFileEncodingError(path, 4, null)) || '';
    if (text !== last) {
      last = text;
      const lines = text.replace(/\n+$/, '').split('\n');
      win.title = lines[0] || 'jazari';
      const body = styled(lines.slice(1).join('\n'));
      label.attributedStringValue = body;
      // The window is as tall as its text needs, never under its minimum, and grows with more
      // rows (pin.rs lists at most 12) until the screen is full. Its width is the user's.
      const textH = Math.ceil(body.size.height) + 4;
      const f = win.frame;
      const room = vis.size.height - 32;
      const h = Math.min(win.frameRectForContentRect($.NSMakeRect(0, 0, f.size.width, Math.max(minH, textH + 12))).size.height, room);
      win.setFrameDisplay($.NSMakeRect(f.origin.x, f.origin.y + f.size.height - h, f.size.width, h), true);
      label.frame = $.NSMakeRect(10, win.contentView.frame.size.height - 6 - textH, win.contentView.frame.size.width - 20, textH);
    }
    const until = $.NSDate.dateWithTimeIntervalSinceNow(1.0);
    while (true) {
      const ev = app.nextEventMatchingMaskUntilDateInModeDequeue(-1, until, $.NSDefaultRunLoopMode, true);
      if (ev.isNil()) break;
      app.sendEvent(ev);
    }
    if (!win.isVisible) break;
  }
}
