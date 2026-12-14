import { neon } from '@neondatabase/serverless';

export function hasDatabaseUrl(): boolean {
  return Boolean(process.env.DATABASE_URL?.trim());
}

export function getSql() {
  const url = process.env.DATABASE_URL;
  if (!url) {
    throw new Error(
      'DATABASE_URL is not configured. Link Neon Postgres in Vercel or run `vercel env pull .env.local`.'
    );
  }
  return neon(url);
}
