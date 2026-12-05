<template>
  <v-container class="fill-height" fluid>
    <v-row justify="center" align="center">
      <v-col cols="12" sm="8" md="5" lg="4">
        <v-card class="pa-6">
          <div class="text-h5 mb-4">Reset password</div>
          <template v-if="!sent">
            <p class="text-body-2 mb-3">Enter the email address of your account. We send you a link to set a new password.</p>
            <v-form @submit.prevent="send">
              <v-text-field v-model="email" label="Email" type="email" autocomplete="email" autofocus class="mb-3" />
              <v-btn type="submit" color="primary" block :loading="busy" :disabled="!email.includes('@')">Send link</v-btn>
            </v-form>
          </template>
          <v-alert v-else type="success" variant="tonal">If an account with this address exists, an email with a link is on its way. The link is valid for 24 hours.</v-alert>
          <v-alert v-if="error" type="error" variant="tonal" density="compact" class="mt-3">{{ error }}</v-alert>
          <div class="text-center mt-4"><router-link :to="{ name: 'login' }" class="text-body-2">Back to sign in</router-link></div>
        </v-card>
      </v-col>
    </v-row>
  </v-container>
</template>

<script setup lang="ts">
import { ref } from 'vue';
import { api, ApiError } from '@/api/client';

const email = ref('');
const sent = ref(false);
const busy = ref(false);
const error = ref('');

async function send() {
  busy.value = true;
  error.value = '';
  try {
    await api('POST', '/api/v1/auth/forgot-password/', { email: email.value });
    sent.value = true;
  } catch (e) {
    error.value = e instanceof ApiError ? e.messages.join(' ') : 'Request failed';
  } finally {
    busy.value = false;
  }
}
</script>
