<template>
  <div class="editor-frame">
    <div class="editor-scroll">
      <header class="editor-head">
        <div class="editor-head-inner">
          <div class="editor-title">
            <slot name="title" />
          </div>
          <div class="editor-meta">
            <slot name="meta" />
          </div>
        </div>
      </header>
      <div class="editor-body">
        <slot />
      </div>
    </div>
    <aside v-if="$slots.panel" class="editor-panel">
      <slot name="panel" />
    </aside>
  </div>
</template>

<script setup lang="ts">
// Layout for section/finding editors: a sticky header (title, assignee, status, actions), the
// fields at a readable width, and an optional full-height side panel (comments, history).
</script>

<style scoped>
.editor-frame { display: flex; height: 100%; min-height: 0; }
.editor-scroll { flex: 1; min-width: 0; overflow-y: auto; }
.editor-head {
  position: sticky; top: 0; z-index: 3; background: rgba(var(--v-theme-background), 0.92);
  backdrop-filter: blur(6px); border-bottom: 1px solid var(--ax-line);
}
.editor-head-inner { max-width: 1600px; margin: 0 auto; padding: 12px 32px; display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
.editor-title { display: flex; align-items: center; gap: 10px; min-width: 0; flex: 1 1 240px; }
.editor-meta { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.editor-body { max-width: 1600px; margin: 0 auto; padding: 24px 32px 96px; }
.editor-panel { width: 360px; flex-shrink: 0; border-left: 1px solid var(--ax-line); background: rgb(var(--v-theme-surface)); min-height: 0; overflow: hidden; display: flex; flex-direction: column; }
@media (max-width: 960px) {
  .editor-panel { position: fixed; right: 0; top: var(--ax-topbar); bottom: 0; z-index: 6; width: min(360px, 100vw); box-shadow: 0 0 24px rgba(0, 0, 0, 0.25); }
}
@media (max-width: 700px) {
  .editor-head-inner, .editor-body { padding-left: 16px; padding-right: 16px; }
}
</style>
