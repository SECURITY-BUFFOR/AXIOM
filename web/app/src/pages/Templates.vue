<template>
  <list-page ref="list" title="Finding templates" url="/api/v1/findingtemplates/" :params="{ ordering: '-usage' }">
    <template #actions>
      <import-button v-if="auth.can.templateEditor || auth.can.admin" url="/api/v1/findingtemplates/import/" @imported="list?.reload()" />
      <v-btn v-if="auth.can.templateEditor || auth.can.admin" color="primary" prepend-icon="mdi-plus" :loading="busy" @click="create">New template</v-btn>
    </template>
    <template #default="{ items }">
      <v-table class="ax-table">
        <thead><tr><th>Title</th><th>Risk</th><th class="d-none d-sm-table-cell">Languages</th><th class="d-none d-sm-table-cell">Tags</th><th class="d-none d-sm-table-cell">Used</th><th class="d-none d-sm-table-cell">Updated</th></tr></thead>
        <tbody>
          <tr v-for="t in items as Template[]" :key="t.id" class="list-row" @click="router.push({ name: 'template', params: { templateId: t.id } })">
            <td><router-link :to="{ name: 'template', params: { templateId: t.id } }" class="row-link" @click.stop>{{ main(t)?.data.title || 'Untitled template' }}</router-link></td>
            <td><span v-if="main(t)?.risk_level" class="d-inline-flex align-center" style="gap: 6px"><span class="sev-dot" :class="`sev-bg-${main(t)!.risk_level}`" />{{ main(t)!.risk_level }}</span></td>
            <td class="muted d-none d-sm-table-cell">{{ t.translations.map((x) => x.language).join(', ') }}</td>
            <td class="d-none d-sm-table-cell"><v-chip v-for="g in t.tags" :key="g" size="x-small" class="mr-1">{{ g }}</v-chip></td>
            <td class="d-none d-sm-table-cell">{{ t.usage_count }}</td>
            <td class="muted d-none d-sm-table-cell">{{ relative(t.updated) }}</td>
          </tr>
        </tbody>
      </v-table>
    </template>
  </list-page>
</template>

<script setup lang="ts">
import { ref } from 'vue';
import { useRouter } from 'vue-router';
import ListPage from '@/components/ListPage.vue';
import ImportButton from '@/components/ImportButton.vue';
import { api } from '@/api/client';
import type { Template } from '@/api/types';
import { relative } from '@/util/format';
import { useAuthStore } from '@/stores/auth';
import { useToastStore } from '@/stores/toast';

const router = useRouter();
const auth = useAuthStore();
const toast = useToastStore();
const list = ref<{ reload: () => Promise<void> } | null>(null);
const main = (t: Template) => t.translations.find((x) => x.is_main) || t.translations[0];

const busy = ref(false);
async function create() {
  if (busy.value) return;
  busy.value = true;
  try {
    const t = await api<Template>('POST', '/api/v1/findingtemplates/', { tags: [], translations: [{ language: auth.settings?.languages?.[0]?.code || 'en-US', is_main: true, status: 'in-progress', data: { title: 'New template' } }] });
    await router.push({ name: 'template', params: { templateId: t.id } });
  } catch (e) {
    toast.error(e);
  } finally {
    busy.value = false;
  }
}
</script>
