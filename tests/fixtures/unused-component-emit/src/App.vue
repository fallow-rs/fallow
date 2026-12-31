<script setup lang="ts">
import Orphan from "./components/Orphan.vue";
import Renamed from "./components/Renamed.vue";
import TemplateEmit from "./components/TemplateEmit.vue";
import Dynamic from "./components/Dynamic.vue";
import VModelScript from "./components/VModelScript.vue";
import VModelTemplate from "./components/VModelTemplate.vue";
import VModelNested from "./components/VModelNested.vue";
import VModels from "./components/VModels.vue";
import AliasComposed from "./components/AliasComposed.vue";
import AliasCycle from "./components/AliasCycle.vue";
import AliasExtends from "./components/AliasExtends.vue";
import AliasFunction from "./components/AliasFunction.vue";
import AliasGeneric from "./components/AliasGeneric.vue";
import AliasImported from "./components/AliasImported.vue";
import AliasInterface from "./components/AliasInterface.vue";
import AliasMerged from "./components/AliasMerged.vue";
import AliasType from "./components/AliasType.vue";
import ComputedName from "./components/ComputedName.vue";
import OptionsBlock from "./components/OptionsBlock.vue";
import SpreadEvents from "./components/SpreadEvents.vue";
import UnboundArray from "./components/UnboundArray.vue";
import UnboundAttrs from "./components/UnboundAttrs.vue";
import UnboundCall from "./components/UnboundCall.vue";
import UnboundInstance from "./components/UnboundInstance.vue";
import UnboundListeners from "./components/UnboundListeners.vue";
import UnboundModel from "./components/UnboundModel.vue";
import UnboundObject from "./components/UnboundObject.vue";
import UnboundPassed from "./components/UnboundPassed.vue";
import UnboundType from "./components/UnboundType.vue";
import UnboundExternal from "./components/UnboundExternal.vue";
import UnboundMixin from "./components/UnboundMixin.vue";
import UnboundModelEvent from "./components/UnboundModelEvent.vue";
import UnboundNamespace from "./components/UnboundNamespace.vue";
import UnboundOptions from "./components/UnboundOptions.vue";
import UnboundSecondBlock from "./components/UnboundSecondBlock.vue";
</script>

<template>
  <Orphan @saved="noop" />
  <Renamed @change="noop" />
  <TemplateEmit @go="noop" />
  <Dynamic @a="noop" @b="noop" />
  <VModelScript @close="noop" />
  <VModelTemplate @close="noop" />
  <VModelNested @close="noop" />
  <VModels @done="noop" />
  <AliasComposed />
  <AliasCycle />
  <AliasExtends />
  <AliasFunction />
  <AliasGeneric />
  <AliasImported />
  <AliasInterface />
  <AliasMerged />
  <AliasType />
  <ComputedName />
  <OptionsBlock />
  <SpreadEvents />
  <UnboundArray />
  <UnboundAttrs />
  <UnboundCall />
  <UnboundInstance />
  <UnboundListeners />
  <UnboundModel />
  <UnboundObject />
  <UnboundPassed />
  <UnboundType />
  <UnboundExternal />
  <UnboundMixin />
  <UnboundModelEvent />
  <UnboundNamespace />
  <UnboundOptions />
  <UnboundSecondBlock />
</template>
