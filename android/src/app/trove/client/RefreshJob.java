package app.trove.client;

import android.app.job.JobParameters;
import android.app.job.JobService;

public class RefreshJob extends JobService {
    @Override
    public boolean onStartJob(JobParameters params) {
        if (Store.token(this).isEmpty()) return false;
        Sync.soon(this, () -> jobFinished(params, false));
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters params) {
        return false;
    }
}
