import { schedule } from './sender-schedule';

const stop = schedule();
process.on('SIGTERM', stop);
process.on('SIGINT', stop);
