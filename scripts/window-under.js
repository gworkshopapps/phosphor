// Whose window is under a point of the Mac's screen? For click-sweep.sh: it asks before every click, so a click never
// lands in another program's window or in a question from macOS.
// osascript -l JavaScript window-under.js PID ASK ANSWER: reads "x y" lines from the pipe ASK, writes "ok" or
// "other <program>" to the pipe ANSWER, until ASK closes.
ObjC.import('Foundation'); ObjC.import('CoreGraphics'); ObjC.import('stdio')
function run(argv) {
  const pid = Number(argv[0])
  const ask = $.NSFileHandle.fileHandleForReadingAtPath(argv[1]), answer = $.NSFileHandle.fileHandleForWritingAtPath(argv[2])
  for (;;) {
    const data = ask.availableData
    if (!data || Number(data.length) === 0) return
    const [x, y] = $.NSString.alloc.initWithDataEncoding(data, 4).js.trim().split(' ').map(Number)
    // (On screen only, front to back.)
    const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1, 0)))
    const at = list.find(w => {
      const b = w.kCGWindowBounds
      // (Not in the way: the mouse pointer, a small window above everything, and the see-through window the Dock keeps
      // over the whole screen.)
      if (w.kCGWindowLayer > 1000000 || (w.kCGWindowOwnerName === 'Dock' && b.X === 0 && b.Y === 0)) return false
      return w.kCGWindowAlpha > 0 && x >= b.X && x < b.X + b.Width && y >= b.Y && y < b.Y + b.Height
    })
    const said = at && at.kCGWindowOwnerPID === pid ? 'ok\n' : `other ${at ? at.kCGWindowOwnerName : 'the desktop'}\n`
    answer.writeData($.NSString.alloc.initWithUTF8String(said).dataUsingEncoding(4))
  }
}
