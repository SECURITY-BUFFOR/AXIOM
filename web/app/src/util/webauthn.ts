// WebAuthn (FIDO2) helpers: the server sends options with base64url binary fields and expects
// the credential back in the same encoding.

const b64urlToBuf = (s: string): ArrayBuffer => {
  const b64 = s.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((s.length + 3) % 4);
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out.buffer;
};
const bufToB64url = (b: ArrayBuffer | null | undefined): string | null => {
  if (!b) return null;
  let s = '';
  for (const c of new Uint8Array(b)) s += String.fromCharCode(c);
  return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
};

export const webauthnSupported = () => typeof window !== 'undefined' && !!window.PublicKeyCredential && !!navigator.credentials;

/** Registration: `options` is `{publicKey: …}` from `…/mfa/register/fido2/begin/`. */
export async function createCredential(options: any): Promise<Record<string, unknown>> {
  const pk = { ...options.publicKey };
  pk.challenge = b64urlToBuf(pk.challenge);
  pk.user = { ...pk.user, id: b64urlToBuf(pk.user.id) };
  pk.excludeCredentials = (pk.excludeCredentials || []).map((c: any) => ({ ...c, id: b64urlToBuf(c.id) }));
  const cred = (await navigator.credentials.create({ publicKey: pk })) as PublicKeyCredential | null;
  if (!cred) throw new Error('No credential created');
  const r = cred.response as AuthenticatorAttestationResponse;
  return {
    id: cred.id,
    rawId: bufToB64url(cred.rawId),
    type: cred.type,
    response: { attestationObject: bufToB64url(r.attestationObject), clientDataJSON: bufToB64url(r.clientDataJSON) },
    extensions: cred.getClientExtensionResults?.() ?? {},
  };
}

/** Login: `options` is `{publicKey: …}` from `/api/v1/auth/login/fido2/begin/`. */
export async function getCredential(options: any): Promise<Record<string, unknown>> {
  const pk = { ...options.publicKey };
  pk.challenge = b64urlToBuf(pk.challenge);
  pk.allowCredentials = (pk.allowCredentials || []).map((c: any) => ({ ...c, id: b64urlToBuf(c.id) }));
  const cred = (await navigator.credentials.get({ publicKey: pk })) as PublicKeyCredential | null;
  if (!cred) throw new Error('No credential selected');
  const r = cred.response as AuthenticatorAssertionResponse;
  return {
    id: cred.id,
    rawId: bufToB64url(cred.rawId),
    type: cred.type,
    response: {
      authenticatorData: bufToB64url(r.authenticatorData),
      clientDataJSON: bufToB64url(r.clientDataJSON),
      signature: bufToB64url(r.signature),
      userHandle: bufToB64url(r.userHandle),
    },
    extensions: cred.getClientExtensionResults?.() ?? {},
  };
}
