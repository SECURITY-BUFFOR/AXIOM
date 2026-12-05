<template>
  <v-container class="fill-height" fluid>
    <v-row justify="center" align="center">
      <v-col cols="12" sm="8" md="5" lg="4">
        <v-card class="pa-6 text-center">
          <template v-if="!error">
            <v-progress-circular indeterminate class="mb-3" />
            <div>Signing in…</div>
          </template>
          <template v-else>
            <v-alert type="error" variant="tonal" class="mb-4 text-left">{{ error }}</v-alert>
            <v-btn :to="{ name: 'login' }" variant="tonal">Back to sign in</v-btn>
          </template>
        </v-card>
      </v-col>
    </v-row>
  </v-container>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { api, ApiError, qs } from '@/api/client';
import { useAuthStore } from '@/stores/auth';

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
