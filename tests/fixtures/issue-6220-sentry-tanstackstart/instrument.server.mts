import * as Sentry from "@sentry/tanstackstart-react";
import { sentryOptions } from "./src/sentry-options";

Sentry.init(sentryOptions);
