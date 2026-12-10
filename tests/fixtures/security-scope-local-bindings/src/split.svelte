<script module>
import { redirect as go } from "react-router";
</script>
<script>
function viaParameter(go, next) { return go(next); }
function viaImport(next) { return go(next); }
</script>
