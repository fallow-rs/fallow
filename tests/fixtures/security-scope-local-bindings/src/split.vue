<script>
import { redirect as go } from "react-router";
</script>
<script setup>
function viaParameter(go, next) { return go(next); }
function viaImport(next) { return go(next); }
</script>
<template><p>Example</p></template>
