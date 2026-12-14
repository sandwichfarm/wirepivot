<script>
// A text input with a filtered list of suggestions. With `free`, any text is
// accepted; otherwise only an option, or nothing, can be chosen. A plain
// setup() keeps the props visible to Vue when tests instrument this script.
import { ref, computed, watch, useId, onMounted } from "vue";
export default {
  props: {
    modelValue: { type: String, default: "" },
    options: { type: Array, required: true },
    free: Boolean,
    placeholder: String,
    label: String,
    autofocus: Boolean,
  },
  emits: ["update:modelValue", "done", "cancel"],
  setup(props, { emit }) {
    const list = useId();
    const show = (v) => props.options.find((o) => o.value === v)?.label ?? v;
    const text = ref(show(props.modelValue));
    const chosen = computed(() =>
      props.options.find((o) => o.value === props.modelValue && o.cc),
    );
    const open = ref(false),
      active = ref(0),
      input = ref(null);
    onMounted(() => props.autofocus && input.value.select());
    watch(
      () => props.modelValue,
      (v) => (text.value = show(v)),
    );
    const fold = (s) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
    const matches = computed(() => {
      const q = fold(text.value.trim());
      if (!q || q === fold(show(props.modelValue))) return props.options;
      const first = [],
        rest = [];
      for (const o of props.options) {
        const words = [o.label, o.value, o.hint || ""].map(fold);
        if (words.some((w) => w.startsWith(q))) first.push(o);
        else if (words.some((w) => w.includes(q))) rest.push(o);
      }
      return [...first, ...rest];
    });
    watch(matches, () => (active.value = 0));
    function choose(value) {
      open.value = false;
      text.value = show(value);
      emit("update:modelValue", value);
      emit("done", value);
    }
    function enter() {
      const q = text.value.trim();
      if (!q) return choose("");
      if (q === show(props.modelValue)) return choose(props.modelValue);
      const hit = open.value && matches.value[active.value];
      if (hit) choose(hit.value);
      else if (props.free) choose(q);
    }
    function step(by) {
      open.value = true;
      const n = matches.value.length;
      if (n) active.value = (active.value + by + n) % n;
    }
    function cancel() {
      open.value = false;
      text.value = show(props.modelValue);
      emit("cancel");
    }
    function leave() {
      if (!open.value) return;
      open.value = false;
      if (props.free && text.value.trim() !== props.modelValue)
        emit("update:modelValue", text.value.trim());
      else text.value = show(props.modelValue);
      emit("cancel");
    }
    return {
      list,
      text,
      chosen,
      open,
      active,
      input,
      matches,
      choose,
      enter,
      step,
      cancel,
      leave,
    };
  },
};
</script>
<template>
  <span class="suggest">
    <b
      v-if="chosen && text === chosen.label"
      :class="'flag ' + chosen.cc"
      :data-cc="chosen.cc"
    />
    <input
      ref="input"
      v-model="text"
      role="combobox"
      autocomplete="off"
      spellcheck="false"
      :aria-label="label"
      :aria-expanded="open"
      :aria-controls="list"
      :placeholder="placeholder"
      @focus="open = true"
      @input="open = true"
      @blur="leave"
      @keydown.down.prevent="step(1)"
      @keydown.up.prevent="step(-1)"
      @keydown.enter.prevent="enter"
      @keydown.esc.prevent.stop="cancel"
    />
    <ul v-if="open && matches.length" :id="list" role="listbox">
      <li
        v-for="(o, i) in matches.slice(0, 60)"
        :key="o.value"
        role="option"
        :aria-selected="i === active"
        @mousedown.prevent="choose(o.value)"
        @mousemove="active = i"
      >
        <b v-if="o.cc !== undefined" :class="'flag ' + o.cc" :data-cc="o.cc" />
        <span>{{ o.label }}</span><small>{{ o.hint }}</small>
      </li>
    </ul>
  </span>
</template>
