<template>
  <auth-frame title="Set a new password">
    <v-progress-linear v-if="checking" indeterminate />
    <template v-else-if="account && !done">
      <p class="text-body-2 mb-3">For <b>{{ account.username }}</b> ({{ account.email }})</p>
      <v-form @submit.prevent="submit">
        <v-text-field v-model="password" label="New password" type="password" autocomplete="new-password" class="mb-2" />
        <v-text-field v-model="password2" label="Repeat password" type="password" autocomplete="new-password" class="mb-3" />
        <v-btn type="submit" color="primary" block :loading="busy" :disabled="!password || password !== password2">Set password</v-btn>
      </v-form>
    </template>
    <v-alert v-if="done" type="success" variant="tonal">Password changed. You can sign in now.</v-alert>
    <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mt-3">{{ error }}</v-alert>
    <div class="mt-4"><router-link :to="{ name: 'login', query: { local: '1' } }" class="text-body-2">Sign in</router-link></div>
  </auth-frame>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { api, ApiError } from '@/api/client';
import AuthFrame from '@/components/shell/AuthFrame.vue';

// The link carries `#user=<id>&token=<token>` (kept out of server logs).
const params = new URLSearchParams(window.location.hash.replace(/^#/, ''));
const body = { user: params.get('user'), token: params.get('token') || '' };
const account = ref<{ username: string; email: string } | null>(null);
const checking = ref(true);
const password = ref('');
const password2 = ref('');
const busy = ref(false);
const done = ref(false);
const error = ref('');
const msg = (e: unknown) => (e instanceof ApiError ? e.messages.join(' ') : 'Request failed');

onMounted(async () => {
  try {
    account.value = await api('POST', '/api/v1/auth/forgot-password/check/', body);
  } catch (e) {
    error.value = msg(e);
  } finally {
    checking.value = false;
  }
});

async function submit() {
  busy.value = true;
  error.value = '';
  try {
    await api('POST', '/api/v1/auth/forgot-password/reset/', { ...body, password: password.value });
    done.value = true;
  } catch (e) {
    error.value = msg(e);
  } finally {
    busy.value = false;
  }
}
</script>
