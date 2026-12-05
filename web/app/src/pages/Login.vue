<template>
  <v-container class="fill-height" fluid>
    <v-row justify="center" align="center">
      <v-col cols="12" sm="8" md="5" lg="4">
        <v-card class="pa-6">
          <div class="d-flex align-center mb-4">
            <img v-if="branding.logo" :src="branding.logo" alt="" class="login-logo mr-3" />
            <axiom-mark v-else :size="36" class="mr-3" />
            <div>
              <h1 class="ax-h1" style="font-size: 22px">{{ reauth ? 'Confirm it is you' : 'Sign in' }}</h1>
              <div class="ax-meta">{{ branding.appName }}{{ branding.appName === 'AXIOM' ? ' pentest reporting' : '' }}</div>
            </div>
          </div>
          <p v-if="branding.loginText && !reauth" class="login-text mb-4">{{ branding.loginText }}</p>

          <v-form v-if="step === 'password'" @submit.prevent="submitPassword">
            <v-text-field v-model="username" label="Username" autocomplete="username" autofocus :readonly="reauth && !!auth.user" class="mb-3" />
            <v-text-field v-model="password" label="Password" type="password" autocomplete="current-password" class="mb-4" />
            <v-btn type="submit" color="primary" block :loading="busy">Continue</v-btn>
            <div v-if="auth.settings?.features?.forgot_password && !reauth" class="text-center mt-2">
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
              <v-text-field v-model="code" label="Code" autocomplete="one-time-code" inputmode="numeric" autofocus class="mb-4" />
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
        </v-card>
      </v-col>
    </v-row>
  </v-container>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { api, ApiError } from '@/api/client';
import { getCredential, webauthnSupported } from '@/util/webauthn';
import type { LoginResponse, MfaMethod } from '@/api/types';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';
import { branding } from '@/stores/branding';
import AxiomMark from '@/components/shell/AxiomMark.vue';

const auth = useAuthStore();
const toast = useToastStore();
const route = useRoute();
const router = useRouter();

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
    await auth.finishLogin();
    if (route.query.then === 'admin') {
      await auth.enableAdmin();
      toast.success('Superuser permissions enabled');
    }
    const redirect = typeof route.query.redirect === 'string' && route.query.redirect.startsWith('/') ? route.query.redirect : '/';
    await router.replace(redirect);
  }
}

async function run(fn: () => Promise<LoginResponse>) {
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
.login-logo { width: 36px; height: 36px; object-fit: contain; }
.login-text { font-size: 14px; white-space: pre-line; color: rgba(var(--v-theme-on-surface), 0.75); border-left: 3px solid rgb(var(--v-theme-primary)); padding: 2px 0 2px 10px; }
</style>
