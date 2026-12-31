<template>
  <auth-frame :title="reauth ? 'Confirm it is you' : 'Sign in'">
    <p v-if="branding.loginText && !reauth" class="login-text mb-4">{{ branding.loginText }}</p>

    <v-form v-if="step === 'password'" @submit.prevent="submitPassword">
      <v-text-field v-model="username" label="Username" autocomplete="username" autofocus :readonly="reauth && !!auth.user" class="mb-3" />
      <v-text-field v-model="password" label="Password" type="password" autocomplete="current-password" class="mb-4" />
      <v-btn type="submit" color="primary" block :loading="busy">Continue</v-btn>
      <div v-if="auth.settings?.features?.forgot_password && !reauth" class="mt-4">
        <router-link :to="{ name: 'forgot-password' }" class="text-body-2">Forgot password?</router-link>
      </div>
    </v-form>

    <v-form v-else-if="step === 'mfa'" @submit.prevent="submitCode">
      <p class="mb-3">Second factor required.</p>
      <v-select v-model="mfaId" :items="mfaMethods" item-title="name" item-value="id" label="Method" class="mb-3" />
      <template v-if="selectedMfa?.method_type === 'fido2'">
        <v-btn color="primary" block :loading="busy" prepend-icon="mdi-usb-flash-drive" @click="submitFido2">Use security key</v-btn>
      </template>
      <template v-else>
        <v-text-field v-model="code" label="Code" autocomplete="one-time-code" :inputmode="selectedMfa?.method_type === 'backup' ? 'text' : 'numeric'" autofocus class="mb-4" />
        <v-btn type="submit" color="primary" block :loading="busy">Verify</v-btn>
      </template>
      <v-btn variant="text" block class="mt-2" @click="reset">Back</v-btn>
    </v-form>

    <v-form v-else-if="step === 'change-password'" @submit.prevent="submitNewPassword">
      <p class="mb-3">You must set a new password before continuing.</p>
      <v-text-field v-model="newPassword" label="New password" type="password" autocomplete="new-password" class="mb-3" />
      <v-text-field v-model="newPassword2" label="Repeat password" type="password" autocomplete="new-password" class="mb-4" />
      <v-btn type="submit" color="primary" block :loading="busy" :disabled="!newPassword || newPassword !== newPassword2">Set password</v-btn>
    </v-form>

    <template v-if="step === 'password' && ssoProviders.length">
      <div class="d-flex align-center my-4"><v-divider /><span class="mx-3 muted text-caption">or</span><v-divider /></div>
      <v-btn v-for="p in ssoProviders" :key="p.id" block variant="outlined" class="mb-2" prepend-icon="mdi-login" :loading="busy" @click="sso(p)">{{ p.type === 'remoteuser' ? 'Single sign-on' : `Sign in with ${p.name}` }}</v-btn>
    </template>

    <v-alert v-if="error" type="error" variant="tonal" class="mt-4" density="compact">{{ error }}</v-alert>
  </auth-frame>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { useRoute } from 'vue-router';
import { api, ApiError } from '@/api/client';
import { getCredential, webauthnSupported } from '@/util/webauthn';
import type { LoginResponse, MfaMethod } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { branding } from '@/stores/branding';
import { useSignedIn } from '@/composables/signedIn';
import { keepWayBack, wayBackFrom } from '@/util/wayBack';
import AuthFrame from '@/components/shell/AuthFrame.vue';

const auth = useAuthStore();
const route = useRoute();
const signedIn = useSignedIn();

const reauth = computed(() => route.meta.reauth === true);
const step = ref<'password' | 'mfa' | 'change-password'>('password');
const username = ref('');
const password = ref('');
const mfaMethods = ref<MfaMethod[]>([]);
const mfaId = ref<string | null>(null);
const code = ref('');
const newPassword = ref('');
const newPassword2 = ref('');
const busy = ref(false);
const error = ref('');

onMounted(() => {
  if (reauth.value && auth.user) username.value = auth.user.username;
  const asked = auth.asked;
  auth.asked = null;
  if (asked) return void handle(asked);
  // The provider that people are sent to without asking, except after they signed out or it refused.
  const usual = reauth.value ? auth.settings?.default_reauth_provider : auth.settings?.default_auth_provider;
  const provider = ssoProviders.value.find((p) => p.id === usual);
  if (provider && !('local' in route.query)) void sso(provider);
});

function reset() {
  step.value = 'password';
  password.value = '';
  code.value = '';
  error.value = '';
}

async function handle(res: LoginResponse) {
  error.value = '';
  if (res.status === 'mfa-required') {
    mfaMethods.value = (res.mfa || []).filter((m) => m.method_type !== 'fido2' || webauthnSupported());
    mfaId.value = mfaMethods.value[0]?.id ?? null;
    step.value = 'mfa';
  } else if (res.status === 'password-change-required') {
    step.value = 'change-password';
  } else if (res.status === 'success') {
    await signedIn(wayBackFrom(route.query));
  }
}

async function run(fn: () => Promise<LoginResponse>) {
  if (busy.value) return;
  busy.value = true;
  try {
    await handle(await fn());
  } catch (e) {
    error.value = e instanceof ApiError ? e.messages.join(' ') : e instanceof Error ? e.message : 'Login failed';
  } finally {
    busy.value = false;
  }
}

const selectedMfa = computed(() => mfaMethods.value.find((m) => m.id === mfaId.value));
const ssoProviders = computed(() => (auth.settings?.auth_providers ?? []).filter((p: { type: string }) => p.type === 'oidc' || p.type === 'remoteuser') as { id: string; type: string; name: string }[]);

async function sso(p: { id: string; type: string }) {
  if (p.type === 'oidc') {
    const q = reauth.value ? '?reauth=1' : '';
    keepWayBack(wayBackFrom(route.query));
    window.location.href = `/api/v1/auth/login/oidc/${encodeURIComponent(p.id)}/begin/${q}`;
    return;
  }
  await run(() => api<LoginResponse>('POST', '/api/v1/auth/login/remoteuser/', {}));
}

const submitFido2 = () =>
  run(async () => {
    const options = await api('POST', '/api/v1/auth/login/fido2/begin/', {});
    const cred = await getCredential(options);
    return api<LoginResponse>('POST', '/api/v1/auth/login/fido2/complete/', cred);
  });

const submitPassword = () => run(() => auth.login(username.value, password.value));
const submitCode = () => run(() => auth.loginCode(mfaId.value!, code.value));
const submitNewPassword = () => run(() => auth.loginChangePassword(newPassword.value));
</script>

<style scoped>
.login-text { font-size: 14px; white-space: pre-line; color: rgba(var(--v-theme-on-surface), 0.75); border-left: 1px solid var(--ax-line); padding: 2px 0 2px 12px; }
</style>
