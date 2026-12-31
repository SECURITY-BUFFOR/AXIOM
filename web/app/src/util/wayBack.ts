// Where somebody wanted to go before they had to sign in.
import type { LocationQueryRaw } from 'vue-router';

/** A path on this server; anything else leads to the first page. */
export const safePath = (to: unknown) => (typeof to === 'string' && /^\/(?![/\\])/.test(to) ? to : '/');

const KEY = 'after-sso';
const ADMIN = 'after-sso-admin';
/** `admin`: superuser mode was what somebody wanted. */
export type WayBack = { to: string; admin: boolean };
export const wayBackFrom = (query: Record<string, unknown>): WayBack => ({ to: safePath(query.redirect), admin: query.then === 'admin' });
export const queryFor = ({ to, admin }: WayBack): LocationQueryRaw => ({ redirect: to, ...(admin && { then: 'admin' }) });

/** Single sign-on leaves this page, so the way back waits in this tab. */
export function keepWayBack({ to, admin }: WayBack) {
  sessionStorage.setItem(KEY, to);
  sessionStorage.setItem(ADMIN, String(admin));
}
export function takeWayBack(): WayBack {
  const way = { to: safePath(sessionStorage.getItem(KEY)), admin: sessionStorage.getItem(ADMIN) === 'true' };
  sessionStorage.removeItem(KEY);
  sessionStorage.removeItem(ADMIN);
  return way;
}
