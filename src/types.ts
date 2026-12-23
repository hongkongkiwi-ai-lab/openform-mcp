export type Json =
  | string
  | number
  | boolean
  | null
  | { [key: string]: Json | undefined }
  | Json[];

export const QUESTION_TYPES = [
  'short_text',
  'long_text',
  'dropdown',
  'checkboxes',
  'email',
  'phone',
  'number',
  'date',
  'rating',
  'opinion_scale',
  'yes_no',
  'file_upload',
  'url',
] as const;

export type QuestionType = (typeof QUESTION_TYPES)[number];

export const FORM_STATUSES = ['draft', 'published', 'closed'] as const;
export type FormStatus = (typeof FORM_STATUSES)[number];

export const THEME_PRESETS = [
  'midnight',
  'ocean',
  'sunset',
  'forest',
  'lavender',
  'minimal',
] as const;
export type ThemePreset = (typeof THEME_PRESETS)[number];

export interface QuestionConfig {
  id: string;
  type: QuestionType;
  title: string;
  description?: string;
  required: boolean;
  options?: string[];
  minValue?: number;
  maxValue?: number;
  allowedFileTypes?: string[];
  maxFileSize?: number;
  placeholder?: string;
}

export interface Form {
  id: string;
  user_id: string;
  title: string;
  description: string | null;
  slug: string;
  status: FormStatus;
  theme: ThemePreset;
  questions: QuestionConfig[];
  thank_you_message: string;
  created_at: string;
  updated_at: string;
}

export interface FormResponse {
  id: string;
  form_id: string;
  answers: Record<string, Json>;
  submitted_at: string;
}

export interface Env {
  DB: D1Database;
  UPLOADS: R2Bucket;
  OPENFORM_URL?: string;
  MCP_API_KEY?: string;
  ALLOW_UNAUTHENTICATED?: string;
  DEFAULT_USER_ID?: string;
}
