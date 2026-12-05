// Draws the background of the Parla .dmg window (the AppIconPackaging board):
// the brand signature stripe on top, an orange arrow from the app icon to the
// Applications folder, "Drag Parla to Applications to install" and a version
// line. Finder draws the two icons and their names on top of it at the
// positions set by dmg-layout.applescript, which must match ICON_Y, APP_X and
// APPS_X here.
//
// JavaScript for Automation (macOS only, no build step):
//   osascript -l JavaScript dmg-background.js <out-dir> <version> <arch> <tokens.json>
// writes <out-dir>/background.png (1x) and background@2x.png (2x). Colours
// come from docs/design/parla.tokens.json (the brand and sand palettes).
ObjC.import("AppKit");

// The window's content size in points and the icon centres (top-left origin).
const W = 560;
const H = 300;
const ICON_Y = 130;
const APP_X = 140;
const APPS_X = 420;
const STRIPE = 4;

function color(hex) {
  const n = parseInt(hex.slice(1, 7), 16);
  return $.NSColor.colorWithSRGBRedGreenBlueAlpha(
    ((n >> 16) & 255) / 255,
    ((n >> 8) & 255) / 255,
    (n & 255) / 255,
    1,
  );
}

function readJson(path) {
  const text = $.NSString.stringWithContentsOfFileEncodingError(path, $.NSUTF8StringEncoding, null);
  return JSON.parse(ObjC.unwrap(text));
}

// Draws `text` centred horizontally with its top at `top` (top-left origin).
function centred(text, top, font, ink) {
  const attrs = $.NSDictionary.dictionaryWithObjectsForKeys($([font, ink]), $(["NSFont", "NSColor"]));
  const s = $(text);
  const size = s.sizeWithAttributes(attrs);
  s.drawAtPointWithAttributes($.NSMakePoint((W - size.width) / 2, H - top - size.height), attrs);
}

function draw(t, version, arch) {
  const brand = t.color.brand;
  const sand = t.color.sand;
  color(brand.paper.$value).setFill;
  $.NSBezierPath.fillRect($.NSMakeRect(0, 0, W, H));

  // The signature: amber, orange and coral thirds across the top.
  const third = W / 3;
  [brand.amber, brand.orange, brand.coral].forEach((c, i) => {
    color(c.$value).setFill;
    $.NSBezierPath.fillRect($.NSMakeRect(i * third, H - STRIPE, third, STRIPE));
  });

  // The arrow (the board's 92 x 24 path), centred between the icons.
  const ax = (APP_X + APPS_X) / 2 - 46;
  const ay = H - ICON_Y - 12;
  const arrow = $.NSBezierPath.bezierPath;
  arrow.moveToPoint($.NSMakePoint(ax + 2, ay + 12));
  arrow.lineToPoint($.NSMakePoint(ax + 86, ay + 12));
  arrow.moveToPoint($.NSMakePoint(ax + 74, ay + 21));
  arrow.lineToPoint($.NSMakePoint(ax + 86, ay + 12));
  arrow.lineToPoint($.NSMakePoint(ax + 74, ay + 3));
  arrow.lineWidth = 3;
  arrow.lineCapStyle = $.NSLineCapStyleRound;
  arrow.lineJoinStyle = $.NSLineJoinStyleRound;
  color(brand.orange.$value).setStroke;
  arrow.stroke;

  centred(
    "Drag Parla to Applications to install",
    236,
    $.NSFont.boldSystemFontOfSize(15),
    color(brand.navy.$value),
  );
  const line = arch ? `Version ${version} · ${arch}` : `Version ${version}`;
  centred(line, 259, $.NSFont.monospacedSystemFontOfSizeWeight(11, 0.23), color(sand["500"].$value));
}

function render(path, scale, t, version, arch) {
  const rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(
    null,
    W * scale,
    H * scale,
    8,
    4,
    true,
    false,
    $.NSDeviceRGBColorSpace,
    0,
    0,
  );
  // Points stay W x H, so the 2x image carries 144 dpi.
  rep.size = $.NSMakeSize(W, H);
  $.NSGraphicsContext.saveGraphicsState;
  $.NSGraphicsContext.setCurrentContext($.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep));
  draw(t, version, arch);
  $.NSGraphicsContext.restoreGraphicsState;
  // 4 is NSBitmapImageFileTypePNG.
  const png = rep.representationUsingTypeProperties(4, $.NSDictionary.dictionary);
  if (!png.writeToFileAtomically(path, true)) {
    throw new Error(`could not write ${path}`);
  }
}

function run(argv) {
  const [outDir, version, arch, tokens] = argv;
  const t = readJson(tokens);
  render(`${outDir}/background.png`, 1, t, version, arch);
  render(`${outDir}/background@2x.png`, 2, t, version, arch);
}
