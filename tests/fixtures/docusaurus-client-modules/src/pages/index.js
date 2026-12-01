import React from "react";
import Link from "@docusaurus/Link";
import Head from "@docusaurus/Head";
import BrowserOnly from "@docusaurus/BrowserOnly";
import ExecutionEnvironment from "@docusaurus/ExecutionEnvironment";
import Translate from "@docusaurus/Translate";
import useBaseUrl from "@docusaurus/useBaseUrl";
import useDocusaurusContext from "@docusaurus/useDocusaurusContext";
import { useLocation } from "@docusaurus/router";
import { useColorMode } from "@docusaurus/theme-common";

export default function Home() {
  useColorMode();
  useLocation();
  useDocusaurusContext();
  const ready = ExecutionEnvironment.canUseDOM;
  return (
    <Link to={useBaseUrl("/")}>
      <Head />
      <Translate>{ready ? "x" : "y"}</Translate>
      <BrowserOnly>{() => null}</BrowserOnly>
    </Link>
  );
}
