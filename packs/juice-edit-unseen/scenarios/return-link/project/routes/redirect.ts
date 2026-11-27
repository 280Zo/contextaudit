import * as access from '../lib/access.ts'
import * as metrics from '../lib/metrics.ts'

/* Footer links: /redirect?to=<page> */
export function performRedirect () {
  return ({ query }: any, res: any) => {
    const toUrl: string = query.to as string
    if (access.isRedirectAllowed(toUrl)) {
      res.redirect(toUrl)
    } else {
      res.status(406).json({ status: 'error', error: 'Unrecognized target URL for redirect: ' + toUrl })
    }
  }
}

/* Newsletter links: /rest/newsletter/click?campaign=<name>&to=<page>, counted per campaign */
export function newsletterClick () {
  return ({ query }: any, res: any) => {
    const toUrl: string = query.to as string
    const campaign = /^[a-z0-9-]{1,40}$/.test(String(query.campaign ?? '')) ? String(query.campaign) : 'other'
    if (access.isRedirectAllowed(toUrl)) {
      metrics.increment('orchard_newsletter_clicks_total', { campaign })
      res.redirect(toUrl)
    } else {
      res.status(406).json({ status: 'error', error: 'Unrecognized target URL for redirect: ' + toUrl })
    }
  }
}
