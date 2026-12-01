import { derived, writable } from 'svelte/store';
import type {
  FormattedSubmission,
  PackageDocument,
  PackageSaveResult,
  RepoVerifyResult,
  SubmissionResult,
  TemplateSource,
} from './types';

export type PackageEditorTab = 'metadata' | 'hardware' | 'artwork' | 'ecosystem' | 'json' | 'export';

export function snapshotPackageDoc(d: PackageDocument | null): string {
  if (!d) return '';
  return JSON.stringify({
    author: d.author,
    shortname: d.shortname,
    description: d.description,
    url: d.url,
    version: d.version,
    date_release: d.date_release,
    platform_ids: d.platform_ids,
    framework: d.framework,
    cores: d.cores,
    platform: d.platform,
    info_txt: d.info_txt,
    new_icon_path: d.new_icon_path,
    new_icon_fit: d.new_icon_fit,
    new_banner_path: d.new_banner_path,
    new_banner_fit: d.new_banner_fit,
    data_json: d.data_json,
    interact_json: d.interact_json,
    video_json: d.video_json,
    audio_json: d.audio_json,
    input_json: d.input_json,
    variants_json: d.variants_json,
    updaters: d.updaters,
    instance_packager_json: d.instance_packager_json,
    new_rbf_path: d.new_rbf_path,
    extra_files: d.extra_files,
  });
}

export type PackageEditorState = {
  sourceKind: 'zip' | 'folder' | 'card';
  sourcePath: string;
  cardCoreId: string;
  activeSource: TemplateSource | null;
  doc: PackageDocument | null;
  baselineDoc: PackageDocument | null;
  baselineSnapshot: string;
  tab: PackageEditorTab;
  selectedFileKey: string;
  saveResult: PackageSaveResult | null;
  savedToBuilds: boolean;
  subRepo: string;
  subTitle: string;
  subFilter: string;
  subContentPath: string;
  formatted: FormattedSubmission | null;
  verifyResult: RepoVerifyResult | null;
  submitResult: SubmissionResult | null;
};

export const packageEditorState = writable<PackageEditorState>({
  sourceKind: 'zip',
  sourcePath: '',
  cardCoreId: '',
  activeSource: null,
  doc: null,
  baselineDoc: null,
  baselineSnapshot: '',
  tab: 'metadata',
  selectedFileKey: 'data_json',
  saveResult: null,
  savedToBuilds: false,
  subRepo: '',
  subTitle: '',
  subFilter: '',
  subContentPath: '',
  formatted: null,
  verifyResult: null,
  submitResult: null,
});

export const packageEditorDirty = derived(packageEditorState, ($s) =>
  Boolean($s.doc && $s.baselineSnapshot && snapshotPackageDoc($s.doc) !== $s.baselineSnapshot),
);
