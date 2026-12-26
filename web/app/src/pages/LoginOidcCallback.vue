<template>
  <auth-frame :title="error ? 'Sign-in failed' : 'Signing in…'">
    <template v-if="!error">
      <v-progress-circular indeterminate class="mb-3" />
    </template>
    <template v-else>
      <v-alert type="error" variant="tonal" class="mb-4 text-left">{{ error }}</v-alert>
      <v-btn :to="{ name: 'login' }" variant="outlined">Back to sign in</v-btn>
    </template>
  </auth-frame>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { api, ApiError, qs } from '@/api/client';
import { useAuthStore } from '@/stores/auth';
import AuthFrame from '@/components/shell/AuthFrame.vue';

const route = useRoute();
const router = useRouter();
const auth = useAuthStore();
const error = ref('');

onMounted(async () => {
  const q = Object.fromEntries(Object.entries(route.query).map(([k, v]) => [k, Array.isArray(v) ? String(v[0]) : String(v ?? '')]));
  try {
    await api('GET', `/api/v1/auth/login/oidc/${encodeURIComponent(String(route.params.provider))}/complete/${qs(q)}`);
    await auth.finishLogin();
    await router.replace('/');
  } catch (e) {
    error.value = e instanceof ApiError ? e.messages.join(' ') : 'Login failed';
  }
});
</script>
