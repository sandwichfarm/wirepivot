<script>
// A list of short values edited as chips. Enter, a comma or a space adds the
// typed value, Backspace in an empty field removes the last one.
import { ref } from "vue";
export default {
  props: {
    modelValue: { type: Array, required: true },
    placeholder: String,
    label: String,
    max: { type: Number, default: 64 },
    lower: Boolean,
    // Labels to show for some values, such as client names for addresses.
    names: { type: Object, default: () => ({}) },
  },
  emits: ["update:modelValue"],
  setup(props, { emit }) {
    const text = ref("");
    function add() {
      const values = text.value
        .split(/[\s,]+/)
        .map((v) => (props.lower ? v.toLowerCase() : v))
        .filter((v) => v && !props.modelValue.includes(v));
      text.value = "";
      if (values.length)
        emit(
          "update:modelValue",
          [...props.modelValue, ...new Set(values)].slice(0, props.max),
        );
    }
    function key(event) {
      if (["Enter", ",", " "].includes(event.key)) {
        event.preventDefault();
        add();
      } else if (
        event.key === "Backspace" &&
        !text.value &&
        props.modelValue.length
      )
        emit("update:modelValue", props.modelValue.slice(0, -1));
    }
    function remove(i) {
      emit(
        "update:modelValue",
        props.modelValue.filter((_, j) => j !== i),
      );
    }
    return { text, add, key, remove };
  },
};
</script>
<template>
  <div class="chips">
    <code
      v-for="(v, i) in modelValue"
      :key="v"
      :title="names[v] && v"
      :class="{ named: names[v] }"
      >{{ names[v] || v
      }}<button
        type="button"
        class="plain"
        :aria-label="'Remove ' + v"
        @click="remove(i)"
      >
        ×
      </button></code
    ><input
      v-if="modelValue.length < max"
      v-model="text"
      :aria-label="label"
      :placeholder="modelValue.length ? '' : placeholder"
      spellcheck="false"
      autocomplete="off"
      @keydown="key"
      @blur="add"
    />
  </div>
</template>
