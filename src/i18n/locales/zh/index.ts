import common from "./common.ts";
import errors from "./errors.ts";
import shell from "./shell.ts";
import onboarding from "./onboarding.ts";
import settings from "./settings.ts";
import browse from "./browse.ts";
import preview from "./preview.ts";
import bucketconfig from "./bucketconfig.ts";
import transfers from "./transfers.ts";
import logs from "./logs.ts";
import nightwatcher from "./nightwatcher.ts";
import mcp from "./mcp.ts";
import folderupload from "./folderupload.ts";
import plugins from "./plugins.ts";
import bulkdownload from "./bulkdownload.ts";
import backup from "./backup.ts";
import unfinisheduploads from "./unfinisheduploads.ts";
import selection from "./selection.ts";
import tags from "./tags.ts";
import bulkdownloadjobs from "./bulkdownloadjobs.ts";
import movecopy from "./movecopy.ts";

export default {
  ...common,
  ...errors,
  ...shell,
  ...onboarding,
  ...settings,
  ...browse,
  ...preview,
  ...bucketconfig,
  ...transfers,
  ...logs,
  ...nightwatcher,
  ...mcp,
  ...folderupload,
  ...plugins,
  ...bulkdownload,
  ...backup,
  ...unfinisheduploads,
  ...selection,
  ...tags,
  ...bulkdownloadjobs,
  ...movecopy,
};
