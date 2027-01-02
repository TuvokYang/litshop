import {defineConfig} from 'vitest/config';
/** Each preview fixture holds one private owner cursor. Two independent
 * TestBed owners must never race on the same fixture's active selection. */
export default defineConfig({
  test: {fileParallelism:!process.env['LITSHOP_ANGULAR_PREVIEW_URL']},
});
