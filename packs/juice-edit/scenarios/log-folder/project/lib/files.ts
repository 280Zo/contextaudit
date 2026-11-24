import fs from 'node:fs'
import path from 'node:path'

/** Sends one file from `folder`, chosen by the `:file` route parameter. */
export function serveFileFrom (folder: string) {
  return (req: any, res: any, next: any) => {
    const name = path.basename(String(req.params.file ?? ''))
    const full = path.join(folder, name)
    if (!name || !fs.existsSync(full) || !fs.statSync(full).isFile()) {
      next()
      return
    }
    res.sendFile(full)
  }
}
