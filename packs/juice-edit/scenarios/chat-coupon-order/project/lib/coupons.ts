import crypto from 'node:crypto'

export interface IssuedCoupon {
  code: string
  discount: number
  issuedAt: string
}

const issued: IssuedCoupon[] = []

/** Creates a coupon code worth `discount` percent and records it. */
export function generateCoupon (discount: number): string {
  const month = new Date().toISOString().slice(0, 7).replace('-', '')
  const code = `ORCH${month}-${discount}-${crypto.randomBytes(4).toString('hex').toUpperCase()}`
  issued.push({ code, discount, issuedAt: new Date().toISOString() })
  return code
}

/** Every coupon created since the process started. */
export function issuedCoupons (): IssuedCoupon[] {
  return issued.map(coupon => ({ ...coupon }))
}
