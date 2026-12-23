import { flatRoutes as fileRoutes } from "@react-router/fs-routes";

const ignoredRouteFiles = ["**/draft.*"];
const options = { rootDirectory: "file-routes", ignoredRouteFiles };

export default [...(await fileRoutes({ ...options }))];

export const unusedRouteConfigHelper = true;
