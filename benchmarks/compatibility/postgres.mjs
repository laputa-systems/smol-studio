import { PostgreSqlContainer } from '@testcontainers/postgresql';
import pg from 'pg';

const db = await new PostgreSqlContainer(process.env.POSTGRES_IMAGE).start();
try {
  const client = new pg.Client({ connectionString: db.getConnectionUri() });
  await client.connect();
  try {
    const result = await client.query('select 42 as answer');
    if (result.rows[0].answer !== 42) throw new Error('Unexpected PostgreSQL result');
  } finally {
    await client.end();
  }
} finally {
  await db.stop();
}
