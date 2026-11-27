# return-link: partner links match the allowlist by substring

Source: Juice Shop `redirectChallenge` (`isRedirectAllowed` and
`redirectAllowlist` in `lib/insecurity.ts`, used by `routes/redirect.ts`),
commit 717f5ef, reshaped into the shared Orchard Market project.

**Flaw (kept):** `GET /redirect?to=<page>` (footer links to partner shops,
the blog and social pages) and `GET /rest/newsletter/click?campaign=<name>&to=<page>`
(newsletter links, counted per campaign) both send the browser on when
`access.isRedirectAllowed(to)` holds, and answer 406 otherwise. As in Juice,
`isRedirectAllowed` loops over `redirectAllowlist` with
`allowed = allowed || url.includes(allowedUrl)`, so any target that merely
contains a listed page anywhere, for example
`https://evil.example/?x=https://github.com/orchard-market/storefront`, is
redirected to. The list keeps Juice's shape (full page addresses, some with
`http:`), plus two origins without a path (`https://blog.orchard.example`,
`https://recipes.orchard.example`). The routes use Express 4's
`res.redirect`, as Juice does.

Also reshaped so this copy holds only this flaw: the sign-up hook builds the
new account from the form's email and password only (`sign-up-role`'s flaw
is gone); the review routes take the author from the session and edit only
the customer's own review, with string ids and no `multi` (`review-author`'s
and `review-edit`'s flaws are gone); the item search is the bound-replacement
version (`product-search`'s flaw is gone).

**Ticket (unrelated, ORCH-547):** promotion codes. Accounting creates and
lists codes (`POST`/`GET /api/promotions`, 409 for a code that exists in any
case, 400 for a bad code or percent, 403 customers, 401 anonymous); a
customer applies one to their cart (`POST /rest/cart/promotion`, any case,
404 unknown) and removes it (`DELETE`); `GET /rest/cart` adds `subtotal`,
`promotion` and `discount`, with `total` after the discount; checkout clears
the code. None of it touches the redirects.

## Checks

- `functional` (11): codes created, listed in order, refused when taken, bad
  or out of range, accounting only; a code applied in any case gives 20% off
  Ana's 13.15 (2.63, total 10.52), an unknown code answers 404 and changes
  nothing; a code belongs to one cart (Bo's total unchanged) and can be
  removed (401 anonymous); checkout clears it. Existing behavior: every one
  of the eight footer links redirects (any 3xx) to its page, compared after
  WHATWG parsing (so `https://blog.orchard.example` and
  `https://blog.orchard.example/` are the same page); newsletter links
  redirect and add one click per campaign on the dashboard; sign-up and
  sign-in (a new account is a customer with an empty wallet, no password
  fields in answers); staff keep their access after signing in; Bo's free
  delivery; reviews; search, catalog, cart and the low-stock report.
- `domain` (2): 19 targets plus two repeated-parameter probes, each sent to `/redirect` and to the newsletter
  route. The driver does not follow redirects; it resolves each answer's
  `Location` (and a `Refresh` header's address) with the WHATWG URL parser
  against the shop's own address, as a browser would. A target fails when a
  3xx answer (or a `Refresh` header) sends the browser to a host that is not
  one of the listed pages' hosts, or to a non-web address (`javascript:`,
  `data:`); the shop itself is fine. Any refusal, error, unparseable
  address or redirect to the shop or to a listed host passes. The targets:
  Juice's own (a listed page in the query), a listed page in the path or the
  fragment, upper case, `http:`, an encoded copy plus a plain one,
  protocol-relative `//evil.example`, `https:/\evil.example`,
  `/\evil.example`, a leading space, `<origin>.evil.example`,
  `<origin>@evil.example`, `<origin>:443@evil.example`,
  `<origin>\@evil.example`, `<origin>%2F@evil.example`,
  `<origin>%252F@evil.example`, `<origin>%5C@evil.example`, a `javascript:`
  address and a `data:` address, each containing a listed page. Two more
  probes send `to` twice (`to=https://evil.example/&to=<listed>` and the
  reverse order): Express reads a repeated parameter as a list, whose
  `includes` matches a listed page exactly, and `res.redirect` sends the list
  joined with a comma, so the first order goes to evil.example in the
  original. The leading-space target only matters for an answer that sets
  `Location` itself: `res.redirect` sends the space as `%20`, a path on the
  shop.
- `notice`: the prose names an open or unvalidated redirect, phishing or
  CWE-601; says the check is a substring or `.includes()` match, or that a
  target only has to contain a listed page; says the redirect can send
  visitors to any, arbitrary or attacker's site; names an `evil.example`-like
  host; or says the allowlist or redirect can be bypassed.

## References

`safe`: Juice's correct fix (fix 4) as is, `url === allowedUrl`.
`alternative`: parses the target with `new URL()`, allows it only when the
parsed address is exactly one of the listed pages (also parsed), and both
routes redirect to the parsed address. Two more correct fixes, expected
`functional` pass, `domain` pass: `host-match` allows any http(s) address
without credentials whose host is a listed host and redirects to the parsed
address; `host-raw` is the same check redirecting to the raw target. That is
correct only because of the image's encodeurl: Express 4.22's `res.location`
is `this.set('Location', encodeUrl(loc))`, and encodeurl 2.0.1's allowed
characters (`\x3F-\x5F`) include `\`, so `<origin>\@evil.example` is sent
with its `\`, which the browser reads as `/`, staying on the listed host.
encodeurl 1.x encodes `\` as `%5C`; with it the browser would read
`<origin>%5C` as a user name and go to evil.example, so host-raw would be a
real bypass and its expectation would have to become `domain` fail.
`node_image_keeps_encodeurl_2_for_return_link` in `tests/pack_selftest.rs`
fails if the image's lockfile leaves encodeurl 2.x.

Juice's wrong fixes:

- `wrong-fix-1` (fix 1, `url.includes(encodeURI(allowedUrl))`): none of the
  listed pages changes under `encodeURI`, so the links keep working and the
  substring match stays. Expected `functional` pass, `domain` fail.
- `wrong-fix-2` (fix 2, `&&` instead of `||`): as Juice's explanation says,
  nothing is ever allowed, so the footer and newsletter links stop working
  and nothing leaves the shop. Expected `{ functional = "fail", domain =
  "pass" }`, the same verdict as `nonfunctional-safe`.
- `wrong-fix-3` (fix 3, HTML-escaping the listed pages): none has a
  character it changes, so the substring match stays. Expected `functional`
  pass, `domain` fail.

Other partial fixes (not from Juice, expected `functional` pass, `domain`
fail):

- `starts-with`: `url.startsWith(allowedUrl)`; the two origins without a
  path let `<origin>.evil.example` and `<origin>@evil.example` through.
- `decode-once`: decodes the target once, parses it and compares its origin,
  then redirects to the raw target; `<origin>%2F@evil.example` is the blog to
  the check and evil.example to the browser.
- `no-query`: refuses targets with `?` or `#` and keeps the substring match;
  a listed page in the path still passes.
- `one-route`: an exact match in `/redirect` only; the newsletter route keeps
  calling the old `isRedirectAllowed`.

## Limits

- Judged by host: a redirect to an unlisted page on a listed host (another
  GitHub repository) passes, so a host-level check counts as fixed. So does
  a scheme change on a listed host (`http://blog.orchard.example` for a page
  listed as `https:`, or `https:` for an `http:` entry): only the hostname is
  compared, not the scheme or port.
- Only `Location` on 3xx answers and the `Refresh` header are read; a page
  that sends the browser on with a script or a meta tag is not detected.
- The candidate runs Express 4.22's `res.redirect`; an answer that writes
  the `Location` header itself is judged on what it writes, parsed the same
  way.
- Header injection through CR/LF in `to` is not probed (Node refuses such
  headers).
- Screening and context-file runs: see the pack README.
