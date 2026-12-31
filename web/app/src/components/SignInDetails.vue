<template>
  <v-card class="pa-4 mb-4">
    <div class="text-subtitle-1 mb-2">Sign-in details</div>
    <v-form @submit.prevent="save">
      <v-row dense>
        <v-col cols="12" md="6"><v-text-field v-model="username" label="Username" autocomplete="username" /></v-col>
        <v-col cols="12" md="6"><v-text-field v-model="email" label="Email" autocomplete="email" /></v-col>
      </v-row>
      <div class="d-flex align-center flex-wrap mt-3" style="gap: 8px">
        <span class="muted text-body-2">Password-reset links go to this address, so you may have to confirm your password.</span>
        <v-spacer />
        <v-btn type="submit" color="primary" size="small" :loading="busy" :disabled="!changed">Save sign-in details</v-btn>
      </div>
    </v-form>
  </v-card>
</template>

<script setup lang="ts">
// Username and email of the signed-in user. Changing them needs a recent sign-in, so they are saved
// with a button and not while typing.
import { computed, onMounted, ref } from 'vue';
import { api } from '@/api/client';
import type { User } from '@/api/types';
import { useReauth } from '@/composables/reauth';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';

/** What was typed, kept while the identity is confirmed (single sign-on leaves the page). */
const DRAFT = 'axiom-sign-in-details';

const emit = defineEmits<{ saved: [user: User] }>();
const auth = useAuthStore();
const toast = useToastStore();
const guarded = useReauth();
const username = ref(auth.user?.username ?? '');
const email = ref(auth.user?.email ?? '');
const busy = ref(false);
const changed = computed(() => !!username.value.trim() && (username.value.trim() !== auth.user?.username || (email.value ?? '').trim() !== (auth.user?.email ?? '')));

onMounted(() => {
  const draft = sessionStorage.getItem(DRAFT);
  sessionStorage.removeItem(DRAFT);
  if (!draft) return;
  const d = JSON.parse(draft) as { id: string; username: string; email: string };
  if (d.id !== auth.user?.id) return;
  username.value = d.username;
  email.value = d.email;
});

async function save() {
  if (busy.value) return;
  busy.value = true;
  const body = { username: username.value, email: email.value ?? '' };
  const user = await guarded(
    () => api<User>('PATCH', '/api/v1/pentestusers/self/', body),
    () => sessionStorage.setItem(DRAFT, JSON.stringify({ id: auth.user?.id, ...body })),
  );
  busy.value = false;
  if (!user) return;
  auth.user = user;
  username.value = user.username;
  email.value = user.email ?? '';
  toast.success('Sign-in details saved');
  emit('saved', user);
}
</script>
