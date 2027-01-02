import type { LibraryCommand, LibrarySnapshot, Locale, MetadataField } from '../../../../src/library-contracts.js';

export interface PresentedLibraryCommand {
  readonly from: LibrarySnapshot;
  readonly command: LibraryCommand;
}

export interface LibraryLabels extends Record<MetadataField, string> {
  info: string;
  add: string;
  edit: string;
  attachments: string;
  notes: string;
  annotations: string;
  search: string;
  metadataSearch: string;
  more: string;
  next: string;
  noMatches: string;
  noResults: string;
  noResultsWithMore: string;
  sealed: string;
  official: string;
  originals: string;
  recorded: string;
}

export const libraryLabels: Readonly<Record<Locale, LibraryLabels>> = {
  'zh-CN': {
    title: '标题', creators: '作者', date: '日期', publication: '出版物', itemType: '类型',
    doi: 'DOI', url: 'URL', abstractText: '摘要', tags: '标签', collections: '分类',
    info: '文献信息', add: '添加', edit: '编辑', attachments: '附件', notes: '笔记', annotations: '批注',
    search: '搜索文献', metadataSearch: '搜索文献元数据', more: '更多', next: '下一页',
    noMatches: '没有匹配的文献。', noResults: '本页无已核验成果。',
    noResultsWithMore: '本页无已核验成果，可继续下一页。', sealed: '封存成果（归档记录）',
    official: '官方依据', originals: 'HTML 原件', recorded: '记录时间',
  },
  'en-US': {
    title: 'Title', creators: 'Authors', date: 'Date', publication: 'Publication', itemType: 'Type',
    doi: 'DOI', url: 'URL', abstractText: 'Abstract', tags: 'Tags', collections: 'Collections',
    info: 'Details', add: 'Add', edit: 'Edit', attachments: 'Attachments', notes: 'Notes', annotations: 'Annotations',
    search: 'Search literature', metadataSearch: 'Search literature metadata', more: 'More', next: 'Next page',
    noMatches: 'No matching literature.', noResults: 'No verified results on this page.',
    noResultsWithMore: 'No verified results on this page. Continue to the next page.', sealed: 'Sealed result (at publication)',
    official: 'Official receipts', originals: 'HTML originals', recorded: 'Recorded',
  },
};
