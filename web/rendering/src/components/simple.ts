// Small components: <pagebreak>, <qrcode>, <math-latex>, <comma-and-join>.
import katex from 'katex';
import QRCode from 'qrcode';
import { defineComponent, Fragment, h, shallowRef, watch, type PropType, type VNodeArrayChildren } from 'vue';
import { job } from '../context';
import { errorText } from '../messages';
import { track } from '../tasks';
import { hasContent } from '../vnodes';

export const Pagebreak = defineComponent({
  name: 'pagebreak',
  setup() {
    return () => h('div', { class: 'pagebreak', style: { breakAfter: 'page' } });
  },
});

export const QrCode = defineComponent({
  name: 'qrcode',
  props: {
    value: { type: null, default: '' },
    options: { type: Object as PropType<Record<string, unknown>>, default: null },
  },
  setup(props) {
    const src = shallowRef<string | null>(null);
    const key = () => {
      try {
        return JSON.stringify([String(props.value ?? ''), props.options ?? null]);
      } catch {
        return String(props.value ?? '');
      }
    };
    watch(
      key,
      () => {
        const value = String(props.value ?? '');
        const options = { ...(props.options ?? {}) } as QRCode.QRCodeToDataURLOptions;
        void track(
          'qrcode',
          QRCode.toDataURL(value, options).then(
            (url) => {
              src.value = url;
            },
            (err) => {
              src.value = null;
              job().log.warning('QR code could not be rendered', errorText(err));
            },
          ),
        );
      },
      { immediate: true },
    );
    return () => (src.value ? h('img', { class: 'qrcode', src: src.value, alt: '' }) : null);
  },
});

function isFalse(value: unknown): boolean {
  return value === false || value === 'false' || value === 0 || value === '0';
}

export const MathLatex = defineComponent({
  name: 'math-latex',
  props: {
    text: { type: null, default: '' },
    displayMode: { type: null, default: true },
  },
  setup(props) {
    return () => {
      const display = !isFalse(props.displayMode);
      let html = '';
      try {
        html = katex.renderToString(String(props.text ?? ''), {
          displayMode: display,
          throwOnError: false,
          output: 'htmlAndMathml',
        });
      } catch (err) {
        job().log.warning('Math could not be rendered', errorText(err));
      }
      return h(display ? 'div' : 'span', { class: display ? 'math-display' : 'math-inline', innerHTML: html });
    };
  },
});

export const CommaAndJoin = defineComponent({
  name: 'comma-and-join',
  props: {
    comma: { type: String, default: ', ' },
    and: { type: String, default: ' and ' },
    axiomSlotOrder: { type: Array as PropType<string[]>, default: null },
  },
  setup(props, { slots }) {
    return () => {
      const names = [...(props.axiomSlotOrder ?? []), ...Object.keys(slots)].filter(
        (name, i, all) => name !== 'default' && all.indexOf(name) === i && typeof slots[name] === 'function',
      );
      const parts: VNodeArrayChildren[] = [];
      for (const name of names) {
        const out = slots[name]!();
        if (hasContent(out)) parts.push(out);
      }
      const children: VNodeArrayChildren = [];
      parts.forEach((part, i) => {
        if (i > 0) children.push(i === parts.length - 1 ? props.and : props.comma);
        children.push(...part);
      });
      return h(Fragment, null, children);
    };
  },
});
